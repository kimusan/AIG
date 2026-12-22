//! The Ecosystem Inspector (Preferences window): everything claude-cli has
//! configured — models, skills, MCP servers, plugins, commands, subagents,
//! hooks, settings — with an editor for the user settings file.

use egui::RichText;

use aig_render::Theme;

use crate::state::{AigState, PermScope, SettingsEditor};

pub fn show(state: &mut AigState, ctx: &egui::Context, theme: &Theme) {
    let mut open = state.show_prefs;
    let t = state.t();
    egui::Window::new(t.prefs_title)
        .open(&mut open)
        // Static size: identical for every tab; per-tab content scrolls.
        .fixed_size([780.0, 560.0])
        .show(ctx, |ui| {
            // Unique id_salt for every ScrollArea: with the default salt the
            // tab strip and the tab content share one persistent state entry,
            // and the horizontal strip clamps the shared offset to its own
            // max_offset of [0, 0] every frame, resetting the vertical scroll
            // (the Settings tab appeared unscrollable).
            egui::ScrollArea::horizontal()
                .id_salt("prefs_section_strip")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, name) in t.prefs_sections.iter().enumerate() {
                            if ui
                                .selectable_label(
                                    state.prefs_section == i,
                                    RichText::new(*name).small(),
                                )
                                .clicked()
                            {
                                if state.prefs_section != i {
                                    // Subtab indices are per-section.
                                    state.prefs_tab = 0;
                                }
                                state.prefs_section = i;
                                // Entering the opencode section refreshes
                                // its catalogues immediately.
                                if i == 2 {
                                    state.oc_eco_last = None;
                                }
                            }
                        }
                    });
                });
            // Second-level tabs for the ecosystem sections (General,
            // Theme and About stand alone). Same id-salt discipline.
            let subtabs: &[&str] = match state.prefs_section {
                1 => t.prefs_tabs,
                2 => t.oc_tabs,
                _ => &[],
            };
            if !subtabs.is_empty() {
                ui.separator();
                egui::ScrollArea::horizontal()
                    .id_salt("prefs_subtab_strip")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if state.prefs_tab >= subtabs.len() {
                                state.prefs_tab = 0;
                            }
                            for (i, tab) in subtabs.iter().enumerate() {
                                if ui
                                    .selectable_label(
                                        state.prefs_tab == i,
                                        RichText::new(*tab).small(),
                                    )
                                    .clicked()
                                {
                                    state.prefs_tab = i;
                                }
                            }
                        });
                    });
            }
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt("prefs_tab_content")
                .show(ui, |ui| match state.prefs_section {
                    0 => general(state, ui, theme, ctx),
                    1 => match state.prefs_tab {
                        0 => models(state, ui, theme),
                        1 => skills(state, ui, theme),
                        2 => mcp(state, ui, theme),
                        3 => plugins(state, ui, theme),
                        4 => commands(state, ui, theme),
                        5 => subagents(state, ui, theme),
                        6 => hooks(state, ui, theme),
                        7 => permissions(state, ui, theme),
                        _ => settings(state, ui, theme),
                    },
                    2 => oc_section(state, ui, theme),
                    3 => theme_tab(state, ui, theme),
                    _ => about(state, ui, theme),
                });
            // egui sizes even a fixed-size window to its content
            // (`Resize::end` uses last_content_size when not resizable), so
            // claim the whole interior — this is what actually keeps the
            // window the same size on every tab.
            ui.expand_to_include_rect(ui.max_rect());
        });
    state.show_prefs = open;
}

/// Theme picker: every builtin theme as a selectable row with color swatches.
fn theme_tab(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    ui.label(RichText::new(t.theme_hint).small().color(theme.text_faint));
    ui.add_space(6.0);
    for pref in aig_render::BUILTIN_THEMES {
        let th = pref.theme();
        let selected = state.theme_pref == *pref;
        let clicked = egui::Frame::new()
            .fill(if selected {
                theme.panel
            } else {
                theme.tool_card
            })
            .stroke(if selected {
                egui::Stroke::new(2.0_f32, theme.accent)
            } else {
                egui::Stroke::new(1.0_f32, theme.border)
            })
            .corner_radius(egui::CornerRadius::same(theme.radius as u8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // The whole row is clickable; the radio is just visual.
                    let _ = ui.radio(selected, "");
                    ui.strong(th.name);
                    // Mini preview: panel, text, accent, bubble colors.
                    for (color, h) in [
                        (th.bg, 22.0),
                        (th.sidebar, 22.0),
                        (th.user_bubble, 22.0),
                        (th.assistant_bubble, 22.0),
                        (th.accent, 22.0),
                        (th.success, 22.0),
                    ] {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::new(h, 14.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(3), color);
                    }
                    if th.dark {
                        ui.label(RichText::new(t.dark_label).small().color(theme.text_faint));
                    } else {
                        ui.label(RichText::new(t.light_label).small().color(theme.text_faint));
                    }
                });
            })
            .response
            .interact(egui::Sense::click())
            .clicked();
        if clicked {
            state.theme_pref = *pref;
            // Picking a builtin leaves custom-theme mode.
            state.selected_custom_theme = None;
        }
        ui.add_space(4.0);
    }

    // Custom themes (§9): TOML files in the config dir's themes folder,
    // hot-reloaded by the run-loop scan.
    ui.add_space(8.0);
    ui.label(
        RichText::new(t.custom_themes)
            .small()
            .strong()
            .color(theme.text_dim),
    );
    ui.horizontal(|ui| {
        if let Some(dir) = AigState::themes_dir() {
            ui.label(
                RichText::new(dir.display().to_string())
                    .small()
                    .color(theme.text_faint),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let open = ui
                .small_button(t.open_themes_folder)
                .on_hover_text(t.open_themes_folder_hint);
            crate::app::a11y_name(&open, t.open_themes_folder_hint);
            if open.clicked() {
                if let Some(dir) = AigState::themes_dir() {
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        state.status = t.save_failed(&e.to_string());
                    } else if let Err(e) = crate::app::open_in_system(&dir) {
                        state.status = t.open_failed(&e);
                    }
                }
            }
            let export = ui
                .small_button(t.export_theme)
                .on_hover_text(t.export_theme_hint);
            crate::app::a11y_name(&export, t.export_theme_hint);
            if export.clicked() {
                if let Some(dir) = AigState::themes_dir() {
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        state.status = t.save_failed(&e.to_string());
                    } else if let Some(path) = rfd::FileDialog::new()
                        .set_title(t.export_theme)
                        .set_directory(&dir)
                        .set_file_name("my-theme.toml")
                        .save_file()
                    {
                        let toml_text = theme.to_toml();
                        match std::fs::write(&path, &toml_text) {
                            Ok(()) => {
                                // Select what was just exported (its
                                // `name` key may differ from the stem).
                                if let Some(stem) =
                                    path.file_stem().map(|s| s.to_string_lossy().into_owned())
                                {
                                    let parsed = aig_render::Theme::from_toml(&toml_text, &stem);
                                    state.selected_custom_theme = Some(parsed.name);
                                }
                                state.scan_custom_themes();
                            }
                            Err(e) => state.status = t.save_failed(&e.to_string()),
                        }
                    }
                }
            }
        });
    });
    ui.label(
        RichText::new(t.custom_themes_hint)
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(4.0);
    let customs = state.custom_themes.clone();
    if customs.is_empty() {
        ui.label(
            RichText::new(t.no_custom_themes)
                .small()
                .color(theme.text_dim),
        );
    }
    for ct in &customs {
        let th = &ct.theme;
        let selected = state.selected_custom_theme.as_deref() == Some(th.name.as_str());
        let clicked = egui::Frame::new()
            .fill(if selected {
                theme.panel
            } else {
                theme.tool_card
            })
            .stroke(if selected {
                egui::Stroke::new(2.0_f32, theme.accent)
            } else {
                egui::Stroke::new(1.0_f32, theme.border)
            })
            .corner_radius(egui::CornerRadius::same(theme.radius as u8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    // The whole row is clickable; the radio is just visual.
                    let _ = ui.radio(selected, "");
                    ui.strong(&th.name);
                    // Mini preview: panel, text, accent, bubble colors.
                    for (color, h) in [
                        (th.bg, 22.0),
                        (th.sidebar, 22.0),
                        (th.user_bubble, 22.0),
                        (th.assistant_bubble, 22.0),
                        (th.accent, 22.0),
                        (th.success, 22.0),
                    ] {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::new(h, 14.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(3), color);
                    }
                    if th.dark {
                        ui.label(RichText::new(t.dark_label).small().color(theme.text_faint));
                    } else {
                        ui.label(RichText::new(t.light_label).small().color(theme.text_faint));
                    }
                });
            })
            .response
            .interact(egui::Sense::click())
            .clicked();
        if clicked {
            state.selected_custom_theme = Some(th.name.clone());
        }
        ui.add_space(4.0);
    }
}

fn card(theme: &Theme, ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(theme.tool_card)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::same(10))
        .stroke(egui::Stroke::new(1.0_f32, theme.border))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

fn empty(theme: &Theme, ui: &mut egui::Ui, msg: &str) {
    ui.label(RichText::new(msg).color(theme.text_faint));
}

// --- tabs -------------------------------------------------------------------

/// AIG's own application preferences (as opposed to the Settings tab, which
/// edits claude-cli's settings.json).
fn general(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme, ctx: &egui::Context) {
    let t = state.t();
    ui.label(RichText::new(t.app_section).strong().color(theme.text));
    ui.add_space(4.0);
    card(theme, ui, |ui| {
        ui.checkbox(&mut state.notify_on_attention, t.desktop_notifications)
            .on_hover_text(t.desktop_notifications_hint);
        // Language (roadmap 30): takes effect the next frame — every
        // surface reads the table through `state.t()`.
        ui.horizontal(|ui| {
            ui.label("Language / 언어:");
            for lang in [crate::i18n::Lang::En, crate::i18n::Lang::Ko] {
                if ui
                    .selectable_label(state.lang == lang, lang.label())
                    .clicked()
                {
                    state.lang = lang;
                }
            }
        });
        // Text scale (roadmap 30): the live zoom factor is the source of
        // truth — also changeable with Ctrl+scroll and Ctrl+=/-/0.
        ui.horizontal(|ui| {
            ui.label(t.text_size);
            let smaller = ui.button("A−").on_hover_text(t.smaller_text);
            crate::app::a11y_name(&smaller, t.smaller_text);
            if smaller.clicked() {
                ctx.set_zoom_factor((ctx.zoom_factor() - 0.1).max(0.75));
            }
            ui.label(
                RichText::new(format!("{:.0}%", ctx.zoom_factor() * 100.0))
                    .color(theme.text_dim)
                    .strong(),
            );
            let bigger = ui.button("A+").on_hover_text(t.larger_text);
            crate::app::a11y_name(&bigger, t.larger_text);
            if bigger.clicked() {
                ctx.set_zoom_factor((ctx.zoom_factor() + 0.1).min(2.5));
            }
            let reset = ui.button(t.reset).on_hover_text(t.back_to_100);
            crate::app::a11y_name(&reset, t.back_to_100);
            if reset.clicked() {
                ctx.set_zoom_factor(1.0);
            }
        });
        ui.label(
            RichText::new(t.text_scale_hint)
                .small()
                .color(theme.text_faint),
        );
        ui.checkbox(&mut state.close_to_tray, t.keep_in_tray)
            .on_hover_text(t.keep_in_tray_hint);
        // On Wayland a window cannot be hidden, so close-to-tray works
        // differently there (window destroyed, Show re-creates it) —
        // say so next to the preference instead of leaving the
        // behavior a surprise.
        if !crate::tray::window_can_hide() {
            ui.label(
                RichText::new(t.keep_in_tray_wayland_note)
                    .small()
                    .color(theme.text_faint),
            );
        }
        ui.horizontal(|ui| {
            ui.label(t.system_tray);
            match &state.tray_status {
                crate::tray::TrayStatus::Active => ui
                    .label(RichText::new(t.tray_active).color(theme.live))
                    .on_hover_text(t.tray_active_hint),
                crate::tray::TrayStatus::Starting => {
                    ui.label(RichText::new(t.tray_starting).color(theme.text_faint))
                }
                crate::tray::TrayStatus::Unavailable(reason) => ui
                    .label(RichText::new(t.tray_unavailable(reason)).color(theme.warning))
                    .on_hover_text(t.tray_unavailable_hint),
            };
        });
        // Where AIG's own settings live — matters for portable installs
        // (a `portable` marker file next to the binary keeps everything
        // beside it). The path can be long; truncate, full on hover.
        if let Some(dir) = crate::app_config::AppConfig::config_dir() {
            let shown = dir.display().to_string();
            ui.horizontal(|ui| {
                ui.label(t.settings_stored_in);
                ui.add(
                    egui::Label::new(RichText::new(shown.clone()).color(theme.text_faint))
                        .truncate(),
                )
                .on_hover_text(t.portable_hover(&shown));
            });
        }
        // Opt-in update checker (roadmap 31).
        ui.separator();
        ui.checkbox(&mut state.check_updates, t.check_updates)
            .on_hover_text(t.check_updates_hint);
        ui.horizontal(|ui| {
            ui.label(t.update_url);
            ui.add(
                egui::TextEdit::singleline(&mut state.update_url)
                    .hint_text(t.update_url_hint)
                    .desired_width(ui.available_width()),
            );
        });
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(t.transcript_section)
            .strong()
            .color(theme.text),
    );
    ui.add_space(4.0);
    card(theme, ui, |ui| {
        ui.checkbox(&mut state.message_filter.hide_system, t.hide_system)
            .on_hover_text(t.hide_system_hint);
        ui.checkbox(&mut state.message_filter.hide_thinking, t.hide_thinking)
            .on_hover_text(t.hide_thinking_hint);
        ui.checkbox(&mut state.message_filter.hide_results, t.hide_results)
            .on_hover_text(t.hide_results_hint);
        ui.checkbox(&mut state.message_filter.hide_commands, t.hide_commands)
            .on_hover_text(t.hide_commands_hint);
    });
    ui.add_space(6.0);
    ui.label(
        RichText::new(t.general_footnote)
            .small()
            .color(theme.text_faint),
    );
}

fn models(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    match &state.config.model {
        Some(m) => {
            card(theme, ui, |ui| {
                ui.label(
                    RichText::new(t.effective_model)
                        .color(theme.text_dim)
                        .small(),
                );
                ui.label(RichText::new(&m.id).strong().color(theme.text).size(18.0));
                ui.label(
                    RichText::new(t.resolved_from(m.source.label()))
                        .small()
                        .color(theme.text_faint),
                );
                if let Some(url) = &m.base_url {
                    ui.label(
                        RichText::new(t.custom_endpoint(url))
                            .small()
                            .color(theme.accent),
                    );
                }
                if m.has_auth_token {
                    ui.label(
                        RichText::new(t.auth_token_present())
                            .small()
                            .color(theme.text_faint),
                    );
                }
                if let Some(sfm) = &m.small_fast_model {
                    ui.label(
                        RichText::new(t.small_fast_model(sfm))
                            .small()
                            .color(theme.text_faint),
                    );
                }
            });
            ui.add_space(6.0);
            ui.label(RichText::new(t.model_note).small().color(theme.text_faint));
        }
        None => {
            ui.label(RichText::new(t.no_model_override).color(theme.text_dim));
            ui.label(
                RichText::new(t.model_sources_checked)
                    .small()
                    .color(theme.text_faint),
            );
        }
    }
    ui.add_space(8.0);
    // One-line `claude -p` round trip (§8). The button only flags the
    // request; `run()` spawns the background thread so it gets the ctx.
    ui.horizontal(|ui| {
        if !state.models_ui.ping_running && !state.models_ui.ping_pending {
            let btn = ui
                .small_button(t.test_model)
                .on_hover_text(t.test_model_hint);
            crate::app::a11y_name(&btn, t.test_model_hint);
            if btn.clicked() {
                state.models_ui.ping_pending = true;
                state.models_ui.ping_result = None;
            }
        } else {
            ui.label(RichText::new(t.testing).small().color(theme.text_dim));
        }
        match &state.models_ui.ping_result {
            Some(crate::state::PingOutcome::Ok { reply, secs }) => {
                ui.label(
                    RichText::new(t.ping_ok(reply, *secs))
                        .small()
                        .color(theme.accent),
                );
            }
            Some(crate::state::PingOutcome::Err(e)) => {
                ui.label(RichText::new(t.ping_err(e)).small().color(theme.tool_error));
            }
            None => {}
        }
    });
    ui.add_space(8.0);
    ui.label(
        RichText::new(t.models_seen_in_sessions)
            .color(theme.text_dim)
            .small(),
    );
    let mut seen: Vec<String> = state
        .index
        .projects
        .iter()
        .flat_map(|p| p.sessions.iter().flat_map(|s| s.models.iter().cloned()))
        .collect();
    seen.sort();
    seen.dedup();
    if seen.is_empty() {
        empty(theme, ui, t.no_models_in_sessions_found);
    } else {
        for m in seen {
            ui.label(RichText::new(format!("· {m}")).color(theme.text));
        }
    }
}

fn skills(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let skills = state.ecosystem.skills.clone();
    if skills.is_empty() {
        return empty(theme, ui, t.no_skills_found);
    }
    for s in &skills {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&s.name).strong().color(theme.text));
                ui.label(
                    RichText::new(format!("[{}]", s.source.label()))
                        .small()
                        .color(theme.accent),
                );
                // Right-aligned actions: preview toggle + open in the
                // system's editor.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let open = ui.small_button(t.open_file).on_hover_text(t.open_file_hint);
                    crate::app::a11y_name(&open, t.open_file_hint);
                    if open.clicked() {
                        if let Err(e) = crate::app::open_in_system(&s.path) {
                            state.status = t.open_failed(&e);
                        }
                    }
                });
            });
            ui.label(RichText::new(&s.description).small().color(theme.text_dim));
            ui.label(
                RichText::new(s.path.display().to_string())
                    .small()
                    .color(theme.text_faint),
            );
            // Inline markdown preview of the skill body (first lines,
            // cached in the ecosystem scan).
            if !s.body_preview.is_empty() {
                let collapsing = egui::CollapsingHeader::new(
                    RichText::new(t.preview).small().color(theme.text_dim),
                )
                .id_salt(format!("skill-preview-{}", s.name))
                .default_open(false)
                .show(ui, |ui| {
                    aig_render::markdown::markdown(ui, theme, &s.body_preview);
                });
                let header = collapsing.header_response.on_hover_text(t.preview_hint);
                crate::app::a11y_name(&header, t.preview_hint);
            }
        });
        ui.add_space(4.0);
    }
}

/// Merge per-chat live MCP reports (§8): tools union per server,
/// status from the report that had one (last wins).
fn merge_live_mcp<'a>(
    reports: impl Iterator<Item = &'a aig_ipc::LiveMcpServer>,
) -> std::collections::BTreeMap<String, aig_ipc::LiveMcpServer> {
    let mut live: std::collections::BTreeMap<String, aig_ipc::LiveMcpServer> = Default::default();
    for s in reports {
        let e = live
            .entry(s.name.clone())
            .or_insert_with(|| aig_ipc::LiveMcpServer {
                name: s.name.clone(),
                status: None,
                tools: Vec::new(),
            });
        e.status = s.status.clone().or_else(|| e.status.clone());
        for tool in &s.tools {
            if !e.tools.contains(tool) {
                e.tools.push(tool.clone());
            }
        }
    }
    live
}

fn mcp(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let servers = state.ecosystem.mcp.clone();
    if servers.is_empty() {
        return empty(theme, ui, t.no_mcp_found);
    }
    // Live MCP info (§8): init messages are the only source of
    // per-server tool lists. Merge across live chats (newest status
    // wins, tools union).
    let live = merge_live_mcp(state.chats.iter().flat_map(|c| c.mcp_servers.iter()));
    // Live status (§8): user-initiated `claude mcp list` health check on
    // a background thread — it actually starts every server, so it is
    // never run automatically. The button only flags the request;
    // `run()` spawns the thread so it gets the ctx.
    ui.horizontal(|ui| {
        if !state.mcp_ui.check_running && !state.mcp_ui.check_pending {
            let btn = ui
                .small_button(t.check_connections)
                .on_hover_text(t.check_connections_hint);
            crate::app::a11y_name(&btn, t.check_connections_hint);
            if btn.clicked() {
                state.mcp_ui.check_pending = true;
                state.mcp_ui.error = None;
            }
        } else {
            ui.label(RichText::new(t.checking).small().color(theme.text_dim));
        }
        if let Some(err) = &state.mcp_ui.error {
            ui.label(
                RichText::new(t.mcp_check_failed(err))
                    .small()
                    .color(theme.tool_error),
            );
        }
    });
    ui.add_space(4.0);
    for s in &servers {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&s.name).strong().color(theme.text));
                ui.label(
                    RichText::new(format!("[{} · {}]", s.transport, s.source.label()))
                        .small()
                        .color(theme.accent),
                );
                if let Some(status) = state.mcp_ui.statuses.get(&s.name) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (text, color) = match status {
                            crate::state::McpStatus::Connected => {
                                (format!("✓ {}", t.mcp_connected), theme.success)
                            }
                            crate::state::McpStatus::Failed(d) => {
                                (format!("✗ {d}"), theme.tool_error)
                            }
                            crate::state::McpStatus::PendingApproval => {
                                (format!("⏸ {}", t.mcp_pending), theme.warning)
                            }
                            crate::state::McpStatus::NotChecked => {
                                (t.mcp_not_checked.to_string(), theme.text_faint)
                            }
                        };
                        ui.label(RichText::new(text).small().color(color));
                    });
                }
            });
            ui.label(
                RichText::new(&s.endpoint)
                    .monospace()
                    .small()
                    .color(theme.text_dim),
            );
            // Tools this server exposed to a live session (init
            // message); folded closed by default like every list.
            if let Some(l) = live.get(&s.name) {
                if l.tools.is_empty() {
                    ui.label(
                        RichText::new(t.mcp_no_tools)
                            .small()
                            .color(theme.text_faint),
                    );
                } else {
                    egui::CollapsingHeader::new(
                        RichText::new(t.mcp_tools_count(l.tools.len())).small(),
                    )
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            for tool in &l.tools {
                                ui.label(
                                    RichText::new(tool)
                                        .monospace()
                                        .small()
                                        .color(theme.text_dim),
                                );
                            }
                        });
                    });
                }
            }
        });
        ui.add_space(4.0);
    }
    // Servers a live session reported but the config scan doesn't know
    // (plugin-provided, or configured after the scan): still show them
    // with their tools.
    for (_, l) in live
        .iter()
        .filter(|(name, _)| !servers.iter().any(|s| &s.name == *name))
    {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&l.name).strong().color(theme.text));
                ui.label(
                    RichText::new(format!("[{}]", t.mcp_live_session))
                        .small()
                        .color(theme.accent),
                );
                if let Some(status) = &l.status {
                    ui.label(RichText::new(status).small().color(theme.text_dim));
                }
            });
            if l.tools.is_empty() {
                ui.label(
                    RichText::new(t.mcp_no_tools)
                        .small()
                        .color(theme.text_faint),
                );
            } else {
                egui::CollapsingHeader::new(
                    RichText::new(t.mcp_tools_count(l.tools.len())).small(),
                )
                .default_open(false)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for tool in &l.tools {
                            ui.label(
                                RichText::new(tool)
                                    .monospace()
                                    .small()
                                    .color(theme.text_dim),
                            );
                        }
                    });
                });
            }
        });
        ui.add_space(4.0);
    }
    ui.label(RichText::new(t.mcp_note).small().color(theme.text_faint));
}

fn plugins(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let plugins = state.ecosystem.plugins.clone();
    if plugins.is_empty() {
        return empty(theme, ui, t.no_plugins_found);
    }
    for p in &plugins {
        card(theme, ui, |ui| {
            ui.label(RichText::new(&p.name).strong().color(theme.text));
            ui.label(
                RichText::new(format!("contributes: {}", p.contributes.join(", ")))
                    .small()
                    .color(theme.text_dim),
            );
            ui.label(
                RichText::new(p.path.display().to_string())
                    .small()
                    .color(theme.text_faint),
            );
        });
        ui.add_space(4.0);
    }
}

fn commands(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let cmds = state.ecosystem.commands.clone();
    if cmds.is_empty() {
        return empty(theme, ui, t.no_commands_found);
    }
    for c in &cmds {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("/{}", c.name))
                    .strong()
                    .color(theme.text),
            );
            ui.label(RichText::new(c.source.label()).small().color(theme.accent));
        });
        ui.label(RichText::new(&c.description).small().color(theme.text_dim));
        ui.add_space(3.0);
    }
    ui.label(
        RichText::new(t.commands_note)
            .small()
            .color(theme.text_faint),
    );
}

fn subagents(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let agents = state.ecosystem.subagents.clone();
    if agents.is_empty() {
        return empty(theme, ui, t.no_subagents_found);
    }
    for a in &agents {
        ui.horizontal(|ui| {
            ui.label(RichText::new(&a.name).strong().color(theme.text));
            ui.label(RichText::new(a.source.label()).small().color(theme.accent));
        });
        ui.label(RichText::new(&a.description).small().color(theme.text_dim));
        ui.add_space(3.0);
    }
}

fn hooks(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    configured_hooks(state, ui, theme);
    recent_hook_activity(state, ui, theme);
    statusline_preview(state, ui, theme);
}

/// The hooks configured in merged settings (what *can* fire).
fn configured_hooks(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    ui.label(RichText::new(t.hooks_configured).strong().color(theme.text));
    ui.add_space(2.0);
    let hooks = state.ecosystem.hooks.clone();
    if hooks.is_empty() {
        empty(theme, ui, t.no_hooks_found);
        return;
    }
    for h in &hooks {
        card(theme, ui, |ui| {
            ui.label(RichText::new(&h.event).strong().color(theme.text));
            if !h.matcher.is_empty() {
                ui.label(
                    RichText::new(format!("matcher: {}", h.matcher))
                        .small()
                        .color(theme.text_faint),
                );
            }
            ui.label(
                RichText::new(&h.command)
                    .monospace()
                    .small()
                    .color(theme.text_dim),
            );
        });
        ui.add_space(4.0);
    }
}

/// Hook runs observed in open sessions and live chats (what *did* fire) —
/// the debug pane: the CLI records hook executions as transcript lines
/// (`system/subtype:*hook*`, `attachment/type:hook_success`).
fn recent_hook_activity(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    ui.add_space(10.0);
    ui.label(
        RichText::new(t.hooks_recent_activity)
            .strong()
            .color(theme.text),
    );
    ui.label(
        RichText::new(t.hooks_recent_hint)
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(2.0);

    let rows = hook_activity_rows(state);
    if rows.is_empty() {
        ui.label(
            RichText::new(t.no_hook_runs)
                .small()
                .color(theme.text_faint),
        );
        return;
    }
    for (
        row_i,
        Row {
            session,
            time,
            activity,
        },
    ) in rows.iter().enumerate()
    {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{} {}", glyph(&activity.kind), activity.title))
                        .strong()
                        .color(theme.text),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(format!("{} · {}", time, session))
                            .small()
                            .color(theme.text_faint),
                    );
                });
            });
            // Enriched record: event, duration, exit code — all optional
            // because older CLI versions recorded less.
            let mut meta = Vec::new();
            if let Some(ev) = &activity.hook_event {
                meta.push(ev.clone());
            }
            if let Some(ms) = activity.duration_ms {
                meta.push(format!("{ms} ms"));
            }
            if let Some(code) = activity.exit_code {
                meta.push(format!("exit {code}"));
            }
            if !meta.is_empty() {
                ui.label(
                    RichText::new(meta.join(" · "))
                        .small()
                        .color(theme.text_dim),
                );
            }
            // Command + captured output, when the record has them.
            let has_details = activity.command.is_some()
                || activity
                    .stdout
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
                || activity
                    .stderr
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty());
            if has_details {
                egui::CollapsingHeader::new(
                    RichText::new(t.hook_output).small().color(theme.text_dim),
                )
                .id_salt(format!("hook-detail-{row_i}-{}", activity.title))
                .default_open(false)
                .show(ui, |ui| {
                    if let Some(cmd) = &activity.command {
                        ui.label(RichText::new(cmd).monospace().small().color(theme.text_dim));
                    }
                    for (label, text) in
                        [("stdout", &activity.stdout), ("stderr", &activity.stderr)]
                    {
                        let Some(text) = text else { continue };
                        if text.trim().is_empty() {
                            continue;
                        }
                        let shown: String = text.trim().chars().take(600).collect();
                        ui.label(
                            RichText::new(format!("{label}: {shown}"))
                                .monospace()
                                .small()
                                .color(theme.text_faint),
                        );
                    }
                });
            }
        });
        ui.add_space(3.0);
    }
}

/// One "Recent activity" row: session label, short time, the record.
struct Row {
    session: String,
    time: String,
    activity: aig_core::sessions::HookActivity,
}

/// Collect the latest hook-run records from open sessions and live chats,
/// newest first, capped. Sessions are walked backwards, so pushing in
/// encounter order yields reverse-chronological rows.
fn hook_activity_rows(state: &AigState) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut push = |label: &str, entries: &[aig_core::TranscriptEntry]| {
        for e in entries.iter().rev() {
            if let Some(activity) = aig_core::sessions::hook_activity(e) {
                rows.push(Row {
                    session: label.to_string(),
                    time: e.timestamp.as_deref().map(short_time).unwrap_or_default(),
                    activity,
                });
            }
        }
    };
    for s in &state.open_sessions {
        push(&s.summary.title, &s.entries);
    }
    for c in &state.chats {
        push(&c.title, &c.entries);
    }
    rows.truncate(20);
    rows
}

/// Tiny status icon per hook record kind.
fn glyph(kind: &str) -> &'static str {
    if kind.contains("error") || kind.contains("fail") {
        "✗"
    } else if kind == "hook_success" {
        "✓"
    } else {
        "⚡"
    }
}

/// "2026-11-20T10:00:00.000Z" -> "2026-11-20 10:00" for the activity rows.
fn short_time(ts: &str) -> String {
    let t = ts.trim_end_matches('Z');
    match t.split_once('T') {
        Some((date, time)) => format!("{date} {}", &time[..time.len().min(5)]),
        None => t.to_string(),
    }
}

/// Statusline preview: show the configured statusLine command and run it
/// once on demand with a synthetic input payload (the same shape the CLI
/// pipes in), so hook authors can iterate without a live session.
fn statusline_preview(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    ui.add_space(10.0);
    ui.label(RichText::new(t.statusline).strong().color(theme.text));
    ui.add_space(2.0);
    let statusline = state.config.settings.get("statusLine").cloned();
    let Some(statusline) = statusline else {
        ui.label(
            RichText::new(t.no_statusline)
                .small()
                .color(theme.text_faint),
        );
        return;
    };
    let command = statusline.get("command").and_then(|v| v.as_str());
    let Some(command) = command else {
        ui.label(
            RichText::new(t.statusline_no_command)
                .small()
                .color(theme.text_faint),
        );
        return;
    };
    ui.label(
        RichText::new(command)
            .monospace()
            .small()
            .color(theme.text_dim),
    );
    if ui.button(t.run_preview).clicked() {
        let input = statusline_input(state);
        match run_statusline(command, &input) {
            Ok(out) => {
                state.hooks_ui.preview = Some(out);
                state.hooks_ui.preview_error = None;
            }
            Err(e) => {
                state.hooks_ui.preview = None;
                state.hooks_ui.preview_error = Some(e);
            }
        }
    }
    if let Some(err) = &state.hooks_ui.preview_error {
        ui.label(RichText::new(err).small().color(theme.text_dim));
    }
    if let Some(out) = &state.hooks_ui.preview {
        ui.label(
            RichText::new(t.preview_first_render)
                .small()
                .color(theme.text_faint),
        );
        // The statusline is a single ANSI-colored line; strip escapes so
        // the preview is readable in the panel.
        let plain: String = strip_ansi(out);
        ui.label(RichText::new(plain).monospace().small().color(theme.text));
    }
}

/// Synthetic statusline payload: the same fields the CLI pipes to the
/// command on a real render, filled with sane stand-in values.
fn statusline_input(state: &AigState) -> String {
    let cwd = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let model = state
        .config
        .model
        .as_ref()
        .map(|m| m.id.clone())
        .unwrap_or_else(|| "claude".into());
    serde_json::json!({
        "hook_event_name": "Status",
        "session_id": "aig-preview",
        "transcript_path": "",
        "cwd": cwd,
        "model": { "id": model, "display_name": model },
        "workspace": { "current_dir": cwd, "project_dir": cwd },
        "version": "aig-preview",
        "output_style": { "name": "default" },
        "cost": {
            "total_cost_usd": 0.0,
            "total_duration_ms": 0,
            "total_lines_added": 0,
            "total_lines_removed": 0
        }
    })
    .to_string()
}

/// Run the statusline command with `input` on stdin, capture stdout.
/// Bounded — a hung statusline must never hang the GUI thread.
fn run_statusline(command: &str, input: &str) -> Result<String, String> {
    run_command_with_timeout(
        command,
        input,
        std::time::Duration::from_secs(3),
        "statusline",
    )
}

/// Run `command` (through the system shell) with `input` on stdin and
/// capture stdout, giving up once it outlives `timeout`.
fn run_command_with_timeout(
    command: &str,
    input: &str,
    timeout: std::time::Duration,
    what: &str,
) -> Result<String, String> {
    use std::io::Write;
    let mut cmd = if cfg!(windows) {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", command]);
        c
    } else {
        let mut c = std::process::Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    // Windows: no cmd flash for the probe.
    crate::app::no_window(&mut cmd);
    let mut child = cmd
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot spawn {what}: {e}"))?;
    {
        let Some(mut stdin) = child.stdin.take() else {
            return Err("cannot write to stdin".into());
        };
        // A command that never reads stdin (e.g. a statusline that just
        // prints) may exit before this write lands — a broken pipe then
        // is normal, not an error; the captured output still counts.
        if let Err(e) = stdin.write_all(input.as_bytes()) {
            if e.kind() != std::io::ErrorKind::BrokenPipe {
                return Err(format!("cannot write input: {e}"));
            }
        }
    } // drop closes stdin — commands reading to EOF finish

    // Collect the output on a helper thread (wait_with_output needs
    // ownership of the child); the caller side enforces the deadline so a
    // hung command can't hang the UI.
    let done = std::sync::mpsc::channel();
    let handle = child;
    std::thread::spawn(move || {
        let out = handle.wait_with_output();
        let _ = done.0.send(out);
    });
    match done
        .1
        .recv_timeout(timeout)
        .map_err(|_| format!("{what} timed out"))?
    {
        Ok(out) if out.status.success() => Ok(String::from_utf8_lossy(&out.stdout).to_string()),
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            Err(format!(
                "exit {}; stderr: {}",
                out.status,
                stderr.trim().chars().take(200).collect::<String>()
            ))
        }
        Err(e) => Err(format!("wait: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Model ping (§8 Models tab): one-line `claude -p` round trip
// ---------------------------------------------------------------------------

/// Handoff slot for the background ping thread.
static PING: std::sync::Mutex<Option<crate::state::PingOutcome>> = std::sync::Mutex::new(None);
static PING_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn ping_set(v: crate::state::PingOutcome) {
    if let Ok(mut g) = PING.lock() {
        *g = Some(v);
        PING_SET.store(true, std::sync::atomic::Ordering::Release);
    }
}

pub(crate) fn ping_take() -> Option<crate::state::PingOutcome> {
    if !PING_SET.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    if let Ok(mut g) = PING.lock() {
        PING_SET.store(false, std::sync::atomic::Ordering::Release);
        return g.take();
    }
    None
}

/// Run a command to completion with piped stdio and a hard deadline —
/// blocking, call on a background thread. The child is reaped on a
/// helper thread so the deadline is enforced even if the command hangs
/// with open pipes.
fn run_bounded(
    path: &std::path::Path,
    args: &[&str],
    secs: u64,
) -> Result<std::process::Output, String> {
    let mut probe = std::process::Command::new(path);
    probe
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // Windows: no console flash for the headless probe.
    crate::app::no_window(&mut probe);
    let spawned = probe.spawn();
    let child = match spawned {
        Ok(c) => c,
        Err(e) => return Err(format!("cannot spawn {}: {e}", path.display())),
    };
    let done = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.0.send(child.wait_with_output());
    });
    match done.1.recv_timeout(std::time::Duration::from_secs(secs)) {
        Ok(r) => r.map_err(|e| format!("wait: {e}")),
        Err(_) => Err("timed out".into()),
    }
}

/// Run `claude -p` with a one-word prompt and measure the round trip.
/// Blocking and bounded (60s — a cold CLI start through nvm can take
/// tens of seconds); call on a background thread.
pub(crate) fn run_model_ping() -> crate::state::PingOutcome {
    let Some(path) = aig_core::config::find_claude_cli() else {
        return crate::state::PingOutcome::Err("claude CLI not found".into());
    };
    let start = std::time::Instant::now();
    match run_bounded(&path, &["-p", "Reply with exactly: OK"], 60) {
        Ok(out) if out.status.success() => {
            let reply = String::from_utf8_lossy(&out.stdout);
            let reply = reply.lines().next().unwrap_or("").trim().to_string();
            if reply.is_empty() {
                crate::state::PingOutcome::Err("empty reply".into())
            } else {
                crate::state::PingOutcome::Ok {
                    reply,
                    secs: start.elapsed().as_secs_f32(),
                }
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            crate::state::PingOutcome::Err(format!(
                "exit {}; stderr: {}",
                out.status,
                stderr.trim().chars().take(200).collect::<String>()
            ))
        }
        Err(e) => crate::state::PingOutcome::Err(e),
    }
}

// ---------------------------------------------------------------------------
// MCP live status (§8 MCP tab): `claude mcp list` health check
// ---------------------------------------------------------------------------

/// Handoff slot for the background MCP-check thread.
static MCP_CHECK: std::sync::Mutex<Option<crate::state::McpCheckResult>> =
    std::sync::Mutex::new(None);
static MCP_CHECK_SET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn mcp_check_set(v: crate::state::McpCheckResult) {
    if let Ok(mut g) = MCP_CHECK.lock() {
        *g = Some(v);
        MCP_CHECK_SET.store(true, std::sync::atomic::Ordering::Release);
    }
}

pub(crate) fn mcp_check_take() -> Option<crate::state::McpCheckResult> {
    if !MCP_CHECK_SET.load(std::sync::atomic::Ordering::Acquire) {
        return None;
    }
    if let Ok(mut g) = MCP_CHECK.lock() {
        MCP_CHECK_SET.store(false, std::sync::atomic::Ordering::Release);
        return g.take();
    }
    None
}

/// Parse one `claude mcp list` line: `name: endpoint <status>`, where
/// the status marker is one of `✓ Connected`, `✗ …`, `⏸ Pending
/// approval`, `Not checked`. Anything else (headers, empty lines) is
/// skipped. Markers are searched in the tail so stdio commands with
/// spaces survive.
fn parse_mcp_line(line: &str) -> Option<(String, crate::state::McpStatus)> {
    let line = strip_ansi(line);
    let (name, rest) = line.split_once(": ")?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let status = if rest.contains("✓ Connected") {
        crate::state::McpStatus::Connected
    } else if let Some(i) = rest.find('✗') {
        crate::state::McpStatus::Failed(rest[i + '✗'.len_utf8()..].trim().to_string())
    } else if rest.contains('⏸') {
        crate::state::McpStatus::PendingApproval
    } else if rest.contains("Not checked") {
        crate::state::McpStatus::NotChecked
    } else {
        return None;
    };
    Some((name.to_string(), status))
}

/// Run `claude mcp list` and parse per-server health. This health-checks
/// (i.e. starts) every configured server, so it is user-initiated and
/// bounded generously (120s); call on a background thread.
pub(crate) fn run_mcp_check() -> crate::state::McpCheckResult {
    let mut result = crate::state::McpCheckResult::default();
    let Some(path) = aig_core::config::find_claude_cli() else {
        result.error = Some("claude CLI not found".into());
        return result;
    };
    match run_bounded(&path, &["mcp", "list"], 120) {
        Ok(out) if out.status.success() => {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                if let Some((name, status)) = parse_mcp_line(line) {
                    result.statuses.insert(name, status);
                }
            }
        }
        Ok(out) => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            result.error = Some(format!(
                "exit {}; stderr: {}",
                out.status,
                stderr.trim().chars().take(200).collect::<String>()
            ));
        }
        Err(e) => result.error = Some(e),
    }
    result
}

/// Strip ANSI escape sequences (colors) from a statusline output string.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            // ESC [ … letter — skip the whole control sequence.
            if chars.peek() == Some(&'[') {
                chars.next();
                for c2 in chars.by_ref() {
                    if c2.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// File a permission scope edits: (project dir or None for user, target
/// path, human label).
fn perm_scope_target(
    state: &AigState,
    scope: PermScope,
) -> Option<(Option<std::path::PathBuf>, std::path::PathBuf)> {
    match scope {
        PermScope::User => Some((None, state.paths.user_settings())),
        PermScope::Project(i) => state.index.projects.get(i).map(|p| {
            (
                Some(p.path.clone()),
                p.path.join(".claude").join("settings.local.json"),
            )
        }),
    }
}

fn permissions(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    // Default scope on first open: the active session's project if it is
    // in the index, else the first indexed project, else user settings.
    if state.permissions_ui.scope.is_none() {
        let active_project = state
            .active_session
            .and_then(|i| state.open_sessions.get(i))
            .and_then(|s| s.summary.project_path.clone())
            .and_then(|path| {
                state
                    .index
                    .projects
                    .iter()
                    .position(|p| p.path == path)
                    .map(PermScope::Project)
            });
        state.permissions_ui.scope = Some(
            active_project
                .or_else(|| (!state.index.projects.is_empty()).then_some(PermScope::Project(0)))
                .unwrap_or(PermScope::User),
        );
    }
    let scope = state.permissions_ui.scope.unwrap_or(PermScope::User);
    let Some((_, target)) = perm_scope_target(state, scope) else {
        empty(theme, ui, t.perm_scope_gone);
        return;
    };

    // Scope switch (or first frame): reload the rules from disk. Unsaved
    // edits are discarded; the diff preview below shows pending edits, so
    // nothing changes silently under the user.
    if state.permissions_ui.loaded_scope != Some(scope) {
        let raw = std::fs::read_to_string(&target).unwrap_or_else(|_| "{}".into());
        let v = serde_json::from_str::<serde_json::Value>(&raw).unwrap_or_default();
        let rules = aig_core::PermissionRules::from_settings(&v);
        state.permissions_ui.original = rules.clone();
        state.permissions_ui.draft = rules;
        state.permissions_ui.loaded_scope = Some(scope);
        state.permissions_ui.add_error = None;
    }

    // Scope picker.
    let mut picked: Option<PermScope> = None;
    let selected = match scope {
        PermScope::User => t.user_settings_label.to_string(),
        PermScope::Project(i) => state
            .index
            .projects
            .get(i)
            .map(|p| p.path.display().to_string())
            .unwrap_or_else(|| t.perm_gone.into()),
    };
    egui::ComboBox::from_id_salt("perm_scope")
        .selected_text(selected)
        .width(ui.available_width())
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(matches!(scope, PermScope::User), t.user_settings_combo)
                .clicked()
            {
                picked = Some(PermScope::User);
            }
            for (i, p) in state.index.projects.iter().enumerate() {
                if ui
                    .selectable_label(
                        matches!(scope, PermScope::Project(j) if j == i),
                        t.project_scope_label(&p.path.display().to_string()),
                    )
                    .clicked()
                {
                    picked = Some(PermScope::Project(i));
                }
            }
        });
    if let Some(p) = picked {
        state.permissions_ui.scope = Some(p);
    }

    ui.label(
        RichText::new(t.perm_save_note(&target.display().to_string()))
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(6.0);

    let perms = &mut state.permissions_ui;
    let dirty = perms.draft != perms.original;

    // The three rule lists.
    let lists: [(&str, egui::Color32, &mut Vec<String>); 3] = [
        (t.perm_allow_list, theme.success, &mut perms.draft.allow),
        (t.perm_ask_list, theme.warning, &mut perms.draft.ask),
        (t.perm_deny_list, theme.tool_error, &mut perms.draft.deny),
    ];
    for (title, color, rules) in lists {
        card(theme, ui, |ui| {
            ui.label(RichText::new(title).small().strong().color(color));
            if rules.is_empty() {
                ui.label(RichText::new(t.no_rules).small().color(theme.text_faint));
            }
            let mut to_remove = None;
            for (i, r) in rules.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(r).color(theme.text));
                    if ui
                        .small_button(RichText::new("×").color(theme.text_dim))
                        .on_hover_text(t.remove_rule)
                        .clicked()
                    {
                        to_remove = Some(i);
                    }
                });
            }
            if let Some(i) = to_remove {
                rules.remove(i);
            }
        });
        ui.add_space(4.0);
    }

    // Add a rule: validated text field + target list.
    ui.horizontal(|ui| {
        ui.label(RichText::new(t.add_rule).small().color(theme.text_dim));
        let add = ui.add(
            egui::TextEdit::singleline(&mut perms.add_input)
                .hint_text(t.add_rule_hint)
                .desired_width((ui.available_width() - 220.0).max(80.0)),
        );
        if add.changed() {
            perms.add_error = None;
        }
        let entered = add.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if (entered || ui.small_button(t.add_btn).clicked()) && !perms.add_input.trim().is_empty() {
            let rule = perms.add_input.trim().to_string();
            let dup = perms
                .draft
                .allow
                .iter()
                .chain(&perms.draft.deny)
                .chain(&perms.draft.ask)
                .any(|r| r == &rule);
            if !aig_core::valid_permission_rule(&rule) {
                perms.add_error = Some(t.invalid_rule(&rule));
            } else if dup {
                perms.add_error = Some(t.already_listed(&rule));
            } else {
                perms.draft.allow.push(rule);
                perms.add_input.clear();
                perms.add_error = None;
                add.request_focus();
            }
        }
    });
    if let Some(err) = &perms.add_error {
        ui.label(RichText::new(err).small().color(theme.warning));
    }

    ui.add_space(6.0);

    // Rule-level diff preview of what saving would change.
    if dirty {
        card(theme, ui, |ui| {
            ui.label(
                RichText::new(t.saving_will_change)
                    .small()
                    .strong()
                    .color(theme.text_dim),
            );
            for (key, orig, draft) in [
                ("allow", &perms.original.allow, &perms.draft.allow),
                ("ask", &perms.original.ask, &perms.draft.ask),
                ("deny", &perms.original.deny, &perms.draft.deny),
            ] {
                for r in draft.iter().filter(|r| !orig.contains(r)) {
                    ui.label(
                        RichText::new(format!("+ {key}: {r}"))
                            .small()
                            .color(theme.success),
                    );
                }
                for r in orig.iter().filter(|r| !draft.contains(r)) {
                    ui.label(
                        RichText::new(format!("- {key}: {r}"))
                            .small()
                            .color(theme.tool_error),
                    );
                }
            }
        });
    }

    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.add_enabled(dirty, egui::Button::new(t.save)).clicked() {
            match perm_save(state, scope) {
                Ok(()) => {
                    state.status = t.saved_status(&target.display().to_string());
                }
                Err(e) => state.permissions_ui.save_error = Some(e),
            }
        }
        if ui.add_enabled(dirty, egui::Button::new(t.revert)).clicked() {
            state.permissions_ui.draft = state.permissions_ui.original.clone();
            state.permissions_ui.add_error = None;
        }
        if dirty {
            ui.label(
                RichText::new(t.unsaved_changes)
                    .small()
                    .color(theme.warning),
            );
        }
    });
    if let Some(err) = state.permissions_ui.save_error.take() {
        ui.label(RichText::new(err).small().color(theme.warning));
    }
}

/// Merge the draft rules into the scoped settings file, preserving every
/// other key (and every other `permissions` key). On success the draft
/// becomes the new `original`.
fn perm_save(state: &mut AigState, scope: PermScope) -> Result<(), String> {
    let Some((project_dir, target)) = perm_scope_target(state, scope) else {
        return Err("scope no longer exists".to_string());
    };
    let raw = std::fs::read_to_string(&target).unwrap_or_else(|_| "{}".into());
    let mut v = serde_json::from_str::<serde_json::Value>(&raw).map_err(|e| {
        format!(
            "{} is not valid JSON: {e} — fix it in the Settings tab first",
            target.display()
        )
    })?;
    if !v.is_object() {
        return Err(format!("{} is not a JSON object", target.display()));
    }
    state.permissions_ui.draft.apply_to(&mut v);
    let text = serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into());
    match &project_dir {
        Some(dir) => aig_core::write_project_local_settings(dir, &text),
        None => aig_core::config::write_user_settings(&state.paths, &text),
    }?;
    state.permissions_ui.original = state.permissions_ui.draft.clone();
    state.permissions_ui.save_error = None;
    Ok(())
}

fn settings(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    if state.settings_editor.is_some() {
        let outcome = {
            let Some(editor) = state.settings_editor.as_mut() else {
                return;
            };
            settings_editor_ui(ui, theme, &state.paths, editor, t)
        };
        match outcome {
            EditorOutcome::Saved => {
                state.settings_editor = None;
                state.refresh();
            }
            EditorOutcome::Cancelled => state.settings_editor = None,
            EditorOutcome::None => {}
        }
        return;
    }

    ui.label(
        RichText::new(t.settings_merged_note)
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(4.0);
    let text = serde_json::to_string_pretty(&state.config.settings).unwrap_or_else(|_| "{}".into());
    aig_render::code::code_block(ui, theme, &text, "json", false);

    // Provenance (§8): per key, which file wins and what it overrides.
    if !state.config.settings_sources.is_empty() {
        ui.add_space(8.0);
        ui.label(
            RichText::new(t.settings_provenance)
                .small()
                .strong()
                .color(theme.text_dim),
        );
        ui.label(
            RichText::new(t.settings_provenance_hint)
                .small()
                .color(theme.text_faint),
        );
        ui.add_space(2.0);
        for (path, scopes) in &state.config.settings_sources {
            let Some(effective) = scopes.first() else {
                continue;
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(path)
                        .monospace()
                        .small()
                        .color(theme.text_dim),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if scopes.len() > 1 {
                        let overridden: Vec<&str> =
                            scopes[1..].iter().map(|s| t.scope_label(*s)).collect();
                        ui.label(
                            RichText::new(t.overrides(&overridden.join(", ")))
                                .small()
                                .color(theme.text_faint),
                        );
                    }
                    let color = match effective {
                        aig_core::SettingsScope::Local => theme.warning,
                        aig_core::SettingsScope::Project => theme.accent,
                        aig_core::SettingsScope::User => theme.text_dim,
                    };
                    ui.label(
                        RichText::new(t.scope_label(*effective))
                            .small()
                            .color(color),
                    );
                });
            });
        }
    }

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button(t.edit_user_settings).clicked() {
            let raw = std::fs::read_to_string(state.paths.user_settings())
                .unwrap_or_else(|_| "{}".to_string());
            let pretty = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| serde_json::to_string_pretty(&v).ok())
                .unwrap_or(raw);
            state.settings_editor = Some(SettingsEditor {
                original: pretty.clone(),
                draft: pretty,
                save_error: None,
            });
        }
        ui.label(
            RichText::new(format!("({})", state.paths.user_settings().display()))
                .small()
                .color(theme.text_faint),
        );
    });

    // 1px hover-only marker at the bottom of the tab; lets tests observe
    // the on-screen position of the tab content (scroll offset applied).
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(1.0), egui::Sense::hover());
    let _ = ui.interact(
        rect,
        egui::Id::new("aig-settings-bottom-marker"),
        egui::Sense::hover(),
    );
}

enum EditorOutcome {
    None,
    Saved,
    Cancelled,
}

fn settings_editor_ui(
    ui: &mut egui::Ui,
    theme: &Theme,
    paths: &aig_core::ClaudePaths,
    editor: &mut SettingsEditor,
    t: &'static crate::i18n::Strings,
) -> EditorOutcome {
    let mut outcome = EditorOutcome::None;
    ui.label(
        RichText::new(t.editing_note(&paths.user_settings().display().to_string()))
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(4.0);

    let validation = match serde_json::from_str::<serde_json::Value>(&editor.draft) {
        Err(e) => Some(t.invalid_json(&e.to_string())),
        Ok(v) if !v.is_object() => Some(t.must_be_json_object.to_string()),
        Ok(_) => None,
    };
    let changed = editor.draft != editor.original;

    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut editor.draft)
                    .code_editor()
                    .desired_width(ui.available_width()),
            );
        });

    ui.add_space(4.0);
    ui.horizontal(|ui| match &validation {
        Some(err) => {
            ui.label(RichText::new(err).small().color(theme.warning));
        }
        None => {
            if !changed {
                ui.label(RichText::new(t.unchanged).small().color(theme.text_faint));
            }
        }
    });
    ui.horizontal(|ui| {
        let can_save = validation.is_none() && changed;
        if ui
            .add_enabled(can_save, egui::Button::new(t.save))
            .clicked()
        {
            match aig_core::config::write_user_settings(paths, &editor.draft) {
                Err(e) => editor.save_error = Some(e),
                Ok(()) => outcome = EditorOutcome::Saved,
            }
        }
        if ui.button(t.cancel).clicked() {
            outcome = EditorOutcome::Cancelled;
        }
        if changed && ui.button(t.reset_draft).clicked() {
            editor.draft.clone_from(&editor.original);
        }
    });
    if let Some(err) = editor.save_error.take() {
        ui.label(RichText::new(err).small().color(theme.warning));
    }
    outcome
}

// --- opencode section (§15 step 3) ------------------------------------------

/// What the opencode section says above the tabs. A fetch in flight
/// takes precedence over a stale error: the previous refresh's
/// "service could not be started" must not read as the current state
/// while the catalogues are demonstrably loading (on Windows a fetch
/// takes tens of seconds — the warning-while-loading flash was
/// reported as a bug in its own right).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OcSectionNote {
    None,
    Fetching,
    Error,
}

fn oc_section_note(state: &AigState) -> OcSectionNote {
    if state.oc_eco_running {
        OcSectionNote::Fetching
    } else if state.oc_eco_error.is_some() {
        OcSectionNote::Error
    } else {
        OcSectionNote::None
    }
}

/// The opencode section dispatcher: refresh the catalogues when stale
/// (a minute while the section is viewed; entering it forces a
/// refresh), then render the selected subtab from the shared
/// OcEcosystem data.
fn oc_section(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let stale = state
        .oc_eco_last
        .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(60));
    // Arm a fetch only when none is in flight: this runs every frame,
    // and a fetch takes seconds — re-arming unconditionally would
    // stampede the CLI with concurrent fetch threads whose slowest
    // (timed-out) result lands last and wipes out the good ones.
    if stale && !state.oc_eco_running {
        state.oc_eco_pending = true;
    }
    let t = state.t();
    match oc_section_note(state) {
        OcSectionNote::Fetching => {
            // The catalogues take a few seconds (the fetch shells out
            // to `opencode` once per catalogue; on Windows each spawn
            // is a fresh process boot) — say so rather than flashing
            // "No models available" and friends, and rather than the
            // previous refresh's error.
            ui.label(RichText::new(t.oc_fetching).small().color(theme.text_dim));
            ui.add_space(4.0);
        }
        OcSectionNote::Error => {
            let err = state.oc_eco_error.clone().unwrap_or_default();
            // Actionable notes for the known causes (missing CLI,
            // service that wouldn't start); raw detail otherwise.
            let note = match crate::i18n::oc_error_kind(&err) {
                crate::i18n::OcErrorKind::CliMissing => t.oc_cli_missing(),
                crate::i18n::OcErrorKind::CliTooOld => t.oc_cli_too_old(),
                crate::i18n::OcErrorKind::ServiceFailed => t.oc_service_failed(),
                // Live-chat failure classes can't happen on a catalogue
                // fetch; if one ever does, oc_error classifies it anyway.
                crate::i18n::OcErrorKind::PayloadTooLarge
                | crate::i18n::OcErrorKind::RateLimited
                | crate::i18n::OcErrorKind::Raw => t.oc_error(&err),
            };
            ui.label(RichText::new(note).small().color(theme.warning));
            ui.add_space(4.0);
        }
        OcSectionNote::None => {}
    }
    match state.prefs_tab {
        0 => oc_agents(state, ui, theme),
        1 => oc_models(state, ui, theme),
        2 => oc_commands(state, ui, theme),
        3 => oc_mcp(state, ui, theme),
        4 => oc_plugins(state, ui, theme),
        _ => oc_config(state, ui, theme),
    }
}

/// Agents: the named personas with their model and their permission
/// rules (allow/ask/deny per action+resource, colored like the
/// claude Permissions tab).
fn oc_agents(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let agents = state.oc_eco.agents.clone();
    if agents.is_empty() {
        return empty(theme, ui, t.oc_no_agents);
    }
    for a in &agents {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(a.name.clone().unwrap_or_else(|| a.id.clone()));
                if let Some(mode) = &a.mode {
                    ui.label(RichText::new(mode).small().color(theme.text_dim));
                }
                if let Some(model) = a.model.as_ref().and_then(|m| m.id.clone()) {
                    ui.label(
                        RichText::new(format!("· {model}"))
                            .small()
                            .monospace()
                            .color(theme.text_dim),
                    );
                }
            });
            if let Some(d) = &a.description {
                ui.label(RichText::new(d).small().color(theme.text_dim));
            }
            if !a.permissions.is_empty() {
                ui.add_space(2.0);
                for p in &a.permissions {
                    let field = |k: &str| {
                        p.get(k)
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or("?")
                            .to_string()
                    };
                    let effect = field("effect");
                    let color = match effect.as_str() {
                        "allow" => theme.success,
                        "deny" => theme.tool_error,
                        _ => theme.warning,
                    };
                    ui.label(
                        RichText::new(format!(
                            "{} {} → {}",
                            field("action"),
                            field("resource"),
                            effect
                        ))
                        .monospace()
                        .small()
                        .color(color),
                    );
                }
            }
        });
        ui.add_space(4.0);
    }
}

/// Models: the provider catalogue (`GET /api/model`) — every model
/// offered by every enabled provider, with the default model
/// (`GET /api/model/default`) called out first. Mirrors the claude
/// Models tab's provenance spirit: the "how it's wired" details
/// (provider, package, limits, pricing) are the interesting part.
fn oc_models(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let models = state.oc_eco.models.clone();
    let default = state.oc_eco.default_model.clone();
    if let Some(d) = &default {
        ui.label(
            RichText::new(format!("{}: {}", t.oc_default_model, d.reference()))
                .small()
                .color(theme.accent),
        );
        ui.add_space(4.0);
    }
    if models.is_empty() {
        return empty(theme, ui, t.oc_no_models);
    }
    for m in &models {
        let status = m.status.clone().unwrap_or_else(|| "?".into());
        let status_color = match status.as_str() {
            "active" => theme.success,
            "deprecated" => theme.tool_error,
            _ => theme.warning,
        };
        let is_default = default
            .as_ref()
            .is_some_and(|d| d.reference() == m.reference());
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(m.name.clone().unwrap_or_else(|| m.id.clone()));
                if is_default {
                    ui.label(
                        RichText::new(t.oc_default_model)
                            .small()
                            .color(theme.accent),
                    );
                }
                if let Some(kind) = &m.kind {
                    ui.label(RichText::new(kind.clone()).small().color(theme.text_dim));
                }
                ui.label(RichText::new(status).small().color(status_color));
                if !m.enabled {
                    ui.label(RichText::new("disabled").small().color(theme.text_faint));
                }
            });
            ui.label(
                RichText::new(m.reference())
                    .monospace()
                    .small()
                    .color(theme.text_dim),
            );
            if let Some(limit) = &m.limit {
                let mut parts = Vec::new();
                if let Some(ctx) = limit.context {
                    parts.push(format!("{} {ctx}", t.oc_model_limit));
                }
                if let Some(out) = limit.output {
                    parts.push(format!("out {out}"));
                }
                if !parts.is_empty() {
                    ui.label(
                        RichText::new(parts.join(" · "))
                            .small()
                            .color(theme.text_faint),
                    );
                }
            }
            if let Some(caps) = &m.capabilities {
                let mut parts = Vec::new();
                if caps.tools {
                    parts.push("tools".into());
                }
                if !caps.input.is_empty() {
                    parts.push(format!("{} in", caps.input.join("+")));
                }
                if !caps.output.is_empty() {
                    parts.push(format!("{} out", caps.output.join("+")));
                }
                if !parts.is_empty() {
                    ui.label(
                        RichText::new(parts.join(" · "))
                            .small()
                            .color(theme.text_faint),
                    );
                }
            }
            if !m.variants.is_empty() {
                let ids: Vec<&str> = m.variants.iter().map(|v| v.id.as_str()).collect();
                ui.label(
                    RichText::new(format!("{}: {}", t.oc_variants, ids.join(", ")))
                        .small()
                        .color(theme.text_faint),
                );
            }
            if let Some((in_price, out_price)) = m.price() {
                ui.label(
                    RichText::new(t.oc_model_price(in_price, out_price))
                        .small()
                        .color(theme.text_faint),
                );
            }
        });
        ui.add_space(4.0);
    }
}

/// Commands: name and one-line description, mirroring the claude
/// Commands tab.
fn oc_commands(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let commands = state.oc_eco.commands.clone();
    if commands.is_empty() {
        return empty(theme, ui, t.oc_no_commands);
    }
    for c in &commands {
        card(theme, ui, |ui| {
            ui.strong(&c.name);
            if let Some(d) = &c.description {
                ui.label(RichText::new(d).small().color(theme.text_dim));
            }
        });
        ui.add_space(4.0);
    }
}

/// MCP servers as the service sees them: name plus connection status,
/// colored (connected / failed / waiting).
fn oc_mcp(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let servers = state.oc_eco.mcp.clone();
    if servers.is_empty() {
        return empty(theme, ui, t.oc_no_mcp);
    }
    for s in &servers {
        let status = s.status_str();
        let color = if status.contains("connected") {
            theme.success
        } else if status.contains("failed") || status.contains("error") {
            theme.tool_error
        } else {
            theme.warning
        };
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(&s.name);
                if let Some(title) = &s.title {
                    ui.label(RichText::new(title).small().color(theme.text_dim));
                }
                ui.label(RichText::new(status.clone()).small().color(color));
            });
        });
        ui.add_space(4.0);
    }
}

/// Plugins: id, where it came from (builtin/package), load state.
fn oc_plugins(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let plugins = state.oc_eco.plugins.clone();
    if plugins.is_empty() {
        return empty(theme, ui, t.oc_no_plugins);
    }
    for p in &plugins {
        let status = p.status();
        let color = if status == "active" {
            theme.success
        } else if status == "failed" {
            theme.tool_error
        } else {
            theme.warning
        };
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong(p.id.clone().unwrap_or_else(|| "?".into()));
                ui.label(
                    RichText::new(format!("· {}", p.source_kind()))
                        .small()
                        .color(theme.text_dim),
                );
                ui.label(RichText::new(status.to_string()).small().color(color));
            });
            if let Some(err) = p.state.as_ref().and_then(|s| s.get("error")) {
                ui.label(
                    RichText::new(err.to_string())
                        .small()
                        .color(theme.tool_error),
                );
            }
        });
        ui.add_space(4.0);
    }
}

/// Config provenance: the files and directories opencode resolves its
/// configuration from, outermost first; document layers expose their
/// parsed contents.
fn oc_config(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    ui.label(
        RichText::new(t.oc_config_hint)
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(6.0);
    let layers = state.oc_eco.config.clone();
    if layers.is_empty() {
        return empty(theme, ui, t.oc_no_plugins);
    }
    for (i, layer) in layers.iter().enumerate() {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("#{}", i + 1))
                        .small()
                        .color(theme.text_faint),
                );
                ui.label(
                    RichText::new(layer.kind.clone())
                        .small()
                        .strong()
                        .color(theme.accent),
                );
                if let Some(path) = &layer.path {
                    ui.label(
                        RichText::new(path.clone())
                            .monospace()
                            .small()
                            .color(theme.text_dim),
                    );
                }
            });
            if let Some(info) = &layer.info {
                let pretty = serde_json::to_string_pretty(info).unwrap_or_default();
                egui::CollapsingHeader::new(RichText::new("JSON").small().color(theme.text_dim))
                    .id_salt(format!("oc-config-{i}"))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(pretty)
                                .monospace()
                                .small()
                                .color(theme.text_dim),
                        );
                    });
            }
        });
        ui.add_space(4.0);
    }
}

fn about(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    card(theme, ui, |ui| {
        ui.label(RichText::new("AIG").strong().size(18.0).color(theme.text));
        ui.label(RichText::new(env!("CARGO_PKG_VERSION")).color(theme.text_dim));
        ui.add_space(6.0);
        ui.label(
            RichText::new(if state.claude_found {
                t.claude_cli_found
            } else {
                t.claude_cli_not_found
            })
            .color(if state.claude_found {
                theme.success
            } else {
                theme.warning
            }),
        );
        if let Some(v) = &state.claude_version {
            ui.label(RichText::new(v).small().color(theme.text_dim));
        }
        // The opencode twin (the backends are equals here — the About
        // tab reports on both). The version comes from the transport's
        // one-time CLI resolution (the same source the status bar
        // shows).
        let _ = ui.interact(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0)),
            egui::Id::new("about-claude-cli"),
            egui::Sense::hover(),
        );
        ui.label(
            RichText::new(if state.opencode_found {
                t.oc_cli_found
            } else {
                t.oc_cli_not_found
            })
            .color(if state.opencode_found {
                theme.success
            } else {
                theme.warning
            }),
        );
        if state.opencode_found {
            if let Some(v) = aig_opencode::cli_version() {
                ui.label(
                    RichText::new(format!("opencode {v}"))
                        .small()
                        .color(theme.text_dim),
                );
            }
        }
        let _ = ui.interact(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1.0, 1.0)),
            egui::Id::new("about-opencode-cli"),
            egui::Sense::hover(),
        );
        // Update check (roadmap 31): headline result per source, plus a
        // manual trigger — the startup check is the opt-in pref in
        // General.
        ui.add_space(6.0);
        ui.label(
            RichText::new(t.updates_section)
                .small()
                .strong()
                .color(theme.text_dim),
        );
        if state.update_check_running {
            ui.label(RichText::new(t.checking).small().color(theme.text_faint));
        } else if let Some(report) = &state.update_report {
            for (what, source) in [("claude CLI", &report.claude), ("AIG", &report.aig)] {
                let Some(r) = source else {
                    continue;
                };
                let line = match &r.status {
                    crate::update::SourceStatus::Available { latest } => {
                        t.update_available(what, latest, &r.current)
                    }
                    crate::update::SourceStatus::UpToDate => t.up_to_date(what, &r.current),
                    crate::update::SourceStatus::Failed(e) => t.update_failed(what, e),
                };
                ui.label(RichText::new(line).small().color(theme.text_dim));
            }
        }
        if ui
            .button(t.check_now)
            .on_hover_text(t.check_updates_hint)
            .clicked()
        {
            state.update_check_pending = true;
        }
        // Cache management (§8): search-index stats + full rebuild.
        ui.add_space(6.0);
        ui.label(
            RichText::new(t.search_index_section)
                .small()
                .strong()
                .color(theme.text_dim),
        );
        if state.search_rebuilding {
            ui.label(RichText::new(t.rebuilding).small().color(theme.text_faint));
        } else {
            ui.horizontal(|ui| {
                if let Some((sessions, docs)) = state.search_stats {
                    ui.label(
                        RichText::new(t.n_indexed(sessions, docs))
                            .small()
                            .color(theme.text_dim),
                    );
                }
                let btn = ui
                    .small_button(t.rebuild_index)
                    .on_hover_text(t.rebuild_index_hint);
                crate::app::a11y_name(&btn, t.rebuild_index_hint);
                if btn.clicked() {
                    state.rebuild_search_index();
                }
            });
            // Stats are only asked for once (guard on None); the worker's
            // reply lands via poll_search.
            if state.search_stats.is_none() {
                state.request_search_stats();
            }
        }
        ui.add_space(6.0);
        ui.label(
            RichText::new(t.data_locations)
                .small()
                .color(theme.text_dim),
        );
        for p in [
            state.paths.user_dir.clone(),
            state.paths.projects_dir.clone(),
            state.paths.state_file.clone(),
        ] {
            ui.label(
                RichText::new(p.display().to_string())
                    .small()
                    .color(theme.text_faint),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The About tab treats the backends equally: the claude CLI's
    /// presence line has an opencode twin (field report: "shows
    /// version info about claude, but not about opencode"). Both
    /// status lines must render, whatever the install state.
    #[test]
    fn about_tab_shows_both_backends() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let mut state = AigState {
            show_prefs: true,
            prefs_section: 4, // About
            ..Default::default()
        };

        // Both installed: both status lines render.
        state.claude_found = true;
        state.opencode_found = true;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show(&mut state, ctx, &theme);
        });
        assert!(
            ctx.read_response(egui::Id::new("about-claude-cli"))
                .is_some(),
            "the claude status line must render"
        );
        assert!(
            ctx.read_response(egui::Id::new("about-opencode-cli"))
                .is_some(),
            "the opencode status line must render"
        );

        // Neither installed: both lines still render (as warnings) —
        // the tab reports on both backends either way.
        state.claude_found = false;
        state.opencode_found = false;
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        theme.apply(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            show(&mut state, ctx, &theme);
        });
        assert!(ctx
            .read_response(egui::Id::new("about-claude-cli"))
            .is_some());
        assert!(ctx
            .read_response(egui::Id::new("about-opencode-cli"))
            .is_some());
    }

    /// The preferences window must keep the same size on every tab (fixed
    /// size, content scrolls), and every tab must render headlessly.
    #[test]
    fn prefs_window_size_is_static_across_tabs() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let window_id = egui::Id::new(crate::i18n::EN.prefs_title);
        let mut state = AigState {
            show_prefs: true,
            ..Default::default()
        };

        let window_rect = |ctx: &egui::Context| {
            ctx.memory(|m| m.area_rect(window_id))
                .expect("prefs window has no area state")
        };

        let sections = crate::i18n::EN.prefs_sections;
        let claude_tabs = crate::i18n::EN.prefs_tabs;
        let oc_tabs = crate::i18n::EN.oc_tabs;
        let mut sizes: Vec<(usize, usize, egui::Rect)> = Vec::new();
        // (section, subtab) for every viewable combination.
        let mut views: Vec<(usize, usize)> = vec![(0, 0), (3, 0), (4, 0)];
        for tab in 0..claude_tabs.len() {
            views.push((1, tab));
        }
        for tab in 0..oc_tabs.len() {
            views.push((2, tab));
        }
        for &(section, tab) in &views {
            state.prefs_section = section;
            state.prefs_tab = tab;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(&mut state, ctx, &theme);
            });
            sizes.push((section, tab, window_rect(&ctx)));
            assert!(
                state.show_prefs,
                "window closed itself on section {section} tab {tab}"
            );
        }

        // Run one extra frame on each view to let auto-size settle, then
        // all rects must still be identical.
        for &(section, tab) in &views {
            state.prefs_section = section;
            state.prefs_tab = tab;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(&mut state, ctx, &theme);
            });
            assert_eq!(
                window_rect(&ctx),
                sizes
                    .iter()
                    .find(|(s, t, _)| *s == section && *t == tab)
                    .map(|(_, _, r)| *r)
                    .expect("view was rendered above"),
                "prefs window resized on section {section} tab {tab}"
            );
        }
        let _ = sections;

        // Theme section renders and selectable themes don't panic.
        state.prefs_section = sections
            .iter()
            .position(|name| *name == "Theme")
            .expect("Theme section missing from the EN table");
        state.prefs_tab = 0;
        for pref in aig_render::BUILTIN_THEMES {
            state.theme_pref = *pref;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(&mut state, ctx, &theme);
            });
        }
    }

    /// The Skills tab renders skill cards with the body-preview
    /// collapsible (markdown inside a card inside the window) without
    /// panicking.
    #[test]
    fn skills_tab_renders_with_preview() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut state = AigState::default();
        state.ecosystem.skills.push(aig_core::SkillInfo {
            name: "my-skill".into(),
            description: "does things".into(),
            source: aig_core::ecosystem::Source::User,
            path: std::path::PathBuf::from("/tmp/SKILL.md"),
            body_preview: "## Steps\n\n1. Do it\n".into(),
        });
        state.ecosystem.skills.push(aig_core::SkillInfo {
            name: "empty-body".into(),
            description: "no preview shown".into(),
            source: aig_core::ecosystem::Source::User,
            path: std::path::PathBuf::from("/tmp/SKILL.md"),
            body_preview: String::new(),
        });
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                skills(&mut state, ui, &theme);
            });
        });
    }

    /// The Models tab renders the Test button, the in-flight state, and
    /// both result lines (success with latency, failure) without
    /// panicking — and the handoff slot round-trips an outcome.
    #[test]
    fn models_tab_renders_ping_states() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        // Idle → button visible.
        let mut state = AigState::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                models(&mut state, ui, &theme);
            });
        });

        // In flight → "Testing…" instead of the button.
        state.models_ui.ping_running = true;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                models(&mut state, ui, &theme);
            });
        });

        // Success and failure result lines.
        state.models_ui.ping_running = false;
        state.models_ui.ping_result = Some(crate::state::PingOutcome::Ok {
            reply: "OK".into(),
            secs: 1.25,
        });
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                models(&mut state, ui, &theme);
            });
        });
        state.models_ui.ping_result = Some(crate::state::PingOutcome::Err("boom".into()));
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                models(&mut state, ui, &theme);
            });
        });

        // Handoff slot: set → take → empty again.
        ping_set(crate::state::PingOutcome::Err("x".into()));
        assert!(ping_take().is_some());
        assert!(ping_take().is_none(), "slot empties after one take");
    }

    /// `claude mcp list` line parsing: all four status markers, ANSI
    /// colored output, and non-server lines that must be skipped.
    #[test]
    fn parse_mcp_list_lines() {
        use crate::state::McpStatus as S;
        // stdio command with spaces survives; marker searched in the tail.
        assert_eq!(
            parse_mcp_line("fetch: npx -y @some/fetch-mcp ✓ Connected"),
            Some(("fetch".into(), S::Connected))
        );
        assert_eq!(
            parse_mcp_line("github: https://mcp.github.com/sse ✗ Failed to connect"),
            Some(("github".into(), S::Failed("Failed to connect".into())))
        );
        assert_eq!(
            parse_mcp_line("local: npx foo ⏸ Pending approval"),
            Some(("local".into(), S::PendingApproval))
        );
        assert_eq!(
            parse_mcp_line("managed: something Not checked"),
            Some(("managed".into(), S::NotChecked))
        );
        // ANSI-colored variant of a healthy line.
        assert_eq!(
            parse_mcp_line("\u{1b}[32mfetch: npx -y mcp ✓ Connected\u{1b}[0m"),
            Some(("fetch".into(), S::Connected))
        );
        // Headers, prose, empty lines: no status marker → skipped.
        assert_eq!(parse_mcp_line("No MCP servers configured."), None);
        assert_eq!(parse_mcp_line(""), None);
    }

    /// The MCP tab renders the check button, in-flight state, and
    /// per-card status chips without panicking, and the handoff slot
    /// round-trips a result.
    /// Live MCP reports merge across chats: tools union per server,
    /// status from the report that had one.
    #[test]
    fn live_mcp_merge_unions_tools() {
        let a = aig_ipc::LiveMcpServer {
            name: "gh".into(),
            status: Some("connected".into()),
            tools: vec!["a".into()],
        };
        let b = aig_ipc::LiveMcpServer {
            name: "gh".into(),
            status: None,
            tools: vec!["a".into(), "b".into()],
        };
        let c = aig_ipc::LiveMcpServer {
            name: "other".into(),
            status: None,
            tools: vec![],
        };
        let merged = merge_live_mcp([&a, &b, &c].into_iter());
        assert_eq!(merged.len(), 2);
        let gh = &merged["gh"];
        assert_eq!(gh.status.as_deref(), Some("connected"));
        assert_eq!(gh.tools, vec!["a".to_string(), "b".to_string()]);
        assert!(merged["other"].tools.is_empty());
    }

    /// The MCP tab renders per-server status chips from the background
    /// `claude mcp list` check.
    #[test]
    fn mcp_tab_renders_status_chips() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut state = AigState::default();
        state.ecosystem.mcp.push(aig_core::McpServer {
            name: "fetch".into(),
            transport: "stdio".into(),
            endpoint: "npx -y fetch-mcp".into(),
            source: aig_core::ecosystem::Source::User,
            raw: serde_json::Value::Null,
        });
        state.ecosystem.mcp.push(aig_core::McpServer {
            name: "github".into(),
            transport: "http".into(),
            endpoint: "https://mcp.github.com/sse".into(),
            source: aig_core::ecosystem::Source::Project,
            raw: serde_json::Value::Null,
        });

        // Idle → button + unstatused cards.
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                mcp(&mut state, ui, &theme);
            });
        });

        // In flight → "Checking…".
        state.mcp_ui.check_running = true;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                mcp(&mut state, ui, &theme);
            });
        });

        // Statuses + a check-level error line.
        state.mcp_ui.check_running = false;
        state
            .mcp_ui
            .statuses
            .insert("fetch".into(), crate::state::McpStatus::Connected);
        state.mcp_ui.statuses.insert(
            "github".into(),
            crate::state::McpStatus::Failed("Failed to connect".into()),
        );
        state.mcp_ui.error = Some("exit 1".into());
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                mcp(&mut state, ui, &theme);
            });
        });

        // Handoff slot: set → take → empty again.
        mcp_check_set(crate::state::McpCheckResult::default());
        assert!(mcp_check_take().is_some());
        assert!(mcp_check_take().is_none(), "slot empties after one take");
    }
}

#[cfg(test)]
mod scroll_tests {
    use super::*;

    fn tall_settings_state() -> AigState {
        let mut state = AigState::default();
        // A merged-settings JSON with many long lines — taller and wider
        // than the preferences viewport.
        let mut json = serde_json::Map::new();
        for i in 0..80 {
            json.insert(
                format!("setting_{i:02}"),
                serde_json::Value::String(format!(
                    "a fairly long value line number {i} padded with text to overflow width"
                )),
            );
        }
        state.config.settings = serde_json::Value::Object(json);
        state.prefs_section = crate::i18n::EN
            .prefs_sections
            .iter()
            .position(|name| *name == "Claude")
            .expect("Claude section missing from the EN table");
        state.prefs_tab = crate::i18n::EN
            .prefs_tabs
            .iter()
            .position(|name| *name == "Settings")
            .expect("Settings tab missing from the EN table");
        state
    }

    /// Reproduce the preferences Settings-tab scroll mechanics headlessly:
    /// an outer vertical ScrollArea over the tab content (label + code_block
    /// with its inner horizontal ScrollArea + button), with wheel events
    /// sent at a given pointer position. Returns the bottom-marker rect.
    fn render(state: &mut AigState, wheel_y: f32, pointer: egui::Vec2) -> egui::Rect {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut events = vec![egui::Event::PointerMoved(egui::Pos2::new(
            pointer.x, pointer.y,
        ))];
        if wheel_y != 0.0 {
            events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, wheel_y),
                modifiers: Default::default(),
            });
        }
        let input = egui::RawInput {
            events,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(780.0, 560.0),
            )),
            ..Default::default()
        };

        let mut marker = egui::Rect::NOTHING;
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("prefs_tab_content_test")
                    .show(ui, |ui| {
                        settings(state, ui, &theme);
                        marker = ui.label("BOTTOM-MARKER").rect;
                    });
            });
        });
        marker
    }

    #[test]
    fn settings_tab_content_scrolls_with_mouse_wheel() {
        let mut state = tall_settings_state();

        // First frame: no wheel; the marker must start below the fold.
        let before = render(&mut state, 0.0, egui::vec2(390.0, 280.0));
        assert!(
            before.min.y > 560.0,
            "content does not overflow; test fixture too small: {before:?}"
        );

        // Scroll the wheel down over the middle of the view: the marker
        // must move up into view.
        let after = render(&mut state, -20.0, egui::vec2(390.0, 280.0));
        assert!(
            after.min.y < before.min.y,
            "vertical wheel did not scroll the settings tab: {before:?} -> {after:?}"
        );

        // Scrolling over the code block itself (its inner horizontal
        // ScrollArea) must still let the vertical wheel reach the outer
        // area — this is the reported bug.
        let over_code = render(&mut state, -20.0, egui::vec2(300.0, 200.0));
        assert!(
            over_code.min.y < before.min.y,
            "wheel over the merged-settings code block does not scroll: {before:?} -> {over_code:?}"
        );
    }
}

#[cfg(test)]
mod window_scroll_tests {
    use super::*;

    /// The real preferences window, tall merged settings, wheel events sent
    /// at the pointer: the Settings tab content must actually scroll.
    #[test]
    fn prefs_window_settings_tab_scrolls() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut state = AigState {
            show_prefs: true,
            ..Default::default()
        };
        let mut json = serde_json::Map::new();
        for i in 0..80 {
            json.insert(
                format!("setting_{i:02}"),
                serde_json::Value::String(format!(
                    "a fairly long value line number {i} padded with text to overflow width"
                )),
            );
        }
        state.config.settings = serde_json::Value::Object(json);
        state.prefs_section = crate::i18n::EN
            .prefs_sections
            .iter()
            .position(|name| *name == "Claude")
            .expect("Claude section missing from the EN table");
        state.prefs_tab = crate::i18n::EN
            .prefs_tabs
            .iter()
            .position(|name| *name == "Settings")
            .expect("Settings tab missing from the EN table");

        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 900.0));
        let window_id = egui::Id::new(crate::i18n::EN.prefs_title);

        // Frame 1: window appears, no wheel; marker must start below the fold.
        let input = egui::RawInput {
            events: vec![egui::Event::PointerMoved(screen.center())],
            screen_rect: Some(screen),
            ..Default::default()
        };
        let marker_before = {
            let _ = ctx.run(input, |ctx| {
                show(&mut state, ctx, &theme);
            });
            ctx.read_response(egui::Id::new("aig-settings-bottom-marker"))
                .expect("settings tab bottom marker missing")
                .rect
        };
        let win = ctx
            .memory(|m| m.area_rect(window_id))
            .expect("prefs window missing");
        assert!(
            marker_before.min.y > screen.bottom(),
            "fixture does not overflow the window: {marker_before:?} vs window {win:?}"
        );

        // Wheel down over the middle of the window: marker must move up.
        let pointer = win.center();
        let input = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(pointer),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, -20.0),
                    modifiers: Default::default(),
                },
            ],
            screen_rect: Some(screen),
            ..Default::default()
        };
        let _ = ctx.run(input, |ctx| {
            show(&mut state, ctx, &theme);
        });
        // The wheel lands in ScrollArea state at the end of the frame it
        // was sent in; the scrolled view shows up on the NEXT frame.
        // `read_response` reports the previous frame's rect, so run a
        // second settle frame before reading the marker.
        for _ in 0..2 {
            let input = egui::RawInput {
                events: vec![egui::Event::PointerMoved(pointer)],
                screen_rect: Some(screen),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                show(&mut state, ctx, &theme);
            });
        }
        let marker_after = ctx
            .read_response(egui::Id::new("aig-settings-bottom-marker"))
            .expect("settings tab bottom marker missing")
            .rect;
        assert!(
            marker_after.min.y < marker_before.min.y,
            "wheel over the prefs window did not scroll the Settings tab: \
             {marker_before:?} -> {marker_after:?}, window {win:?}"
        );
    }
}

#[cfg(test)]
mod perm_tests {
    use super::*;
    use aig_core::ClaudePaths;
    use std::fs;
    use std::path::PathBuf;

    /// Fixture: fake home with one indexed project (a real, writable
    /// directory under the system temp root — underscore names only, since
    /// `-` in project dir names is ambiguous when decoded back to a path)
    /// plus a starter `settings.local.json`.
    fn fixture(local_json: &str) -> (AigState, PathBuf, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let home = std::env::temp_dir().join(format!("aig_perm_home_{nanos}"));
        let project = std::env::temp_dir().join(format!("aig_perm_proj_{nanos}"));
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(project.join(".claude")).unwrap();
        fs::write(project.join(".claude/settings.local.json"), local_json).unwrap();

        let encoded = aig_core::paths::encode_project_dir(&project);
        let dir = home.join(".claude/projects").join(encoded);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("s1.jsonl"),
            format!(
                concat!(
                    r#"{{"type":"user","sessionId":"s1","uuid":"u1","cwd":"{}","message":{{"role":"user","content":"hi"}}}}"#,
                    "\n",
                ),
                project.display()
            ),
        )
        .unwrap();

        let mut state = AigState {
            paths: ClaudePaths::with_home(&home),
            ..Default::default()
        };
        state.refresh();
        (state, home, project)
    }

    fn render_tab(state: &mut AigState) {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                permissions(state, ui, &theme);
            });
        });
    }

    /// End to end: the tab loads rules from the project's
    /// settings.local.json, edits merge back preserving every other key,
    /// and the previous file is backed up.
    #[test]
    fn permissions_tab_loads_edits_and_saves() {
        let (mut state, home, project) = fixture(
            r#"{"model":"sonnet","permissions":{"defaultMode":"default","allow":["Bash"]}}"#,
        );
        assert_eq!(state.index.projects.len(), 1);

        render_tab(&mut state);
        // Default scope: the only indexed project.
        assert_eq!(state.permissions_ui.scope, Some(PermScope::Project(0)));
        assert_eq!(state.permissions_ui.draft.allow, vec!["Bash"]);
        assert_eq!(state.permissions_ui.draft, state.permissions_ui.original);

        // Edit: allow one more, drop "Bash", deny something.
        state
            .permissions_ui
            .draft
            .allow
            .push("Read(~/.zshrc)".into());
        state.permissions_ui.draft.allow.remove(0);
        state.permissions_ui.draft.deny.push("Bash(rm:*)".into());

        perm_save(&mut state, PermScope::Project(0)).unwrap();
        assert_eq!(state.permissions_ui.original, state.permissions_ui.draft);

        let raw = fs::read_to_string(project.join(".claude/settings.local.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["model"], "sonnet", "unrelated settings key preserved");
        assert_eq!(
            v["permissions"]["defaultMode"], "default",
            "other permissions key preserved"
        );
        assert_eq!(
            v["permissions"]["allow"],
            serde_json::json!(["Read(~/.zshrc)"])
        );
        assert_eq!(v["permissions"]["deny"], serde_json::json!(["Bash(rm:*)"]));
        // Previous version kept as .bak.
        let bak = fs::read_to_string(project.join(".claude/settings.local.json.bak")).unwrap();
        assert!(bak.contains("\"Bash\""));

        fs::remove_dir_all(&home).unwrap();
        fs::remove_dir_all(&project).unwrap();
    }

    /// A corrupt target file must not be clobbered: save refuses with an
    /// error pointing at the Settings tab.
    #[test]
    fn permissions_save_refuses_invalid_target() {
        let (mut state, home, project) = fixture("definitely not json");
        render_tab(&mut state);
        state.permissions_ui.draft.allow.push("Bash".into());
        let err = perm_save(&mut state, PermScope::Project(0)).unwrap_err();
        assert!(err.contains("not valid JSON"), "{err}");
        // File untouched.
        assert_eq!(
            fs::read_to_string(project.join(".claude/settings.local.json")).unwrap(),
            "definitely not json"
        );
        fs::remove_dir_all(&home).unwrap();
        fs::remove_dir_all(&project).unwrap();
    }

    /// A fetch in flight outranks a stale error in the section note:
    /// after a failed refresh the "service could not be started"
    /// warning must not read as the current state while the retry is
    /// demonstrably loading — on Windows a fetch takes tens of
    /// seconds, so the warning-while-loading flash was its own bug
    /// report.
    #[test]
    fn oc_section_note_fetching_outranks_stale_error() {
        let mut state = AigState::default();
        assert_eq!(oc_section_note(&state), OcSectionNote::None);

        state.oc_eco_error = Some("service did not come up".into());
        assert_eq!(oc_section_note(&state), OcSectionNote::Error);

        state.oc_eco_running = true;
        assert_eq!(
            oc_section_note(&state),
            OcSectionNote::Fetching,
            "a fetch in flight must not show the previous failure's warning"
        );

        state.oc_eco_running = false;
        state.oc_eco_error = None;
        assert_eq!(oc_section_note(&state), OcSectionNote::None);
    }

    /// The opencode section arms exactly one ecosystem fetch at a time:
    /// while a fetch is in flight (`oc_eco_running`), re-renders must
    /// not re-arm `oc_eco_pending`. Without the in-flight guard the
    /// section re-armed on every frame (the app repaints at ≥5 fps) and
    /// each frame spawned a fetch thread that shelled out to `opencode`
    /// eight times — the stampede timed catalogues out, and the slowest
    /// result landed last and blanked the good ones ("no models",
    /// "no MCP servers" with real data on the machine).
    #[test]
    fn oc_section_arms_one_fetch_at_a_time() {
        let mut state = AigState {
            prefs_section: 2, // opencode
            ..AigState::default()
        };
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let render = |state: &mut AigState| {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    oc_section(state, ui, &theme);
                });
            });
        };
        // Stale + idle: arms the fetch.
        render(&mut state);
        assert!(state.oc_eco_pending, "stale data arms a fetch");
        // In flight (the update loop took the pending flag and set
        // running): further frames must not re-arm.
        state.oc_eco_pending = false;
        state.oc_eco_running = true;
        render(&mut state);
        assert!(
            !state.oc_eco_pending,
            "no re-arm while a fetch is in flight"
        );
        // Fetch landed: running cleared, data fresh — stays idle.
        state.oc_eco_running = false;
        state.oc_eco_last = Some(std::time::Instant::now());
        render(&mut state);
        assert!(!state.oc_eco_pending, "fresh data does not re-arm");
    }

    /// The debug pane picks up hook runs recorded in an open session's
    /// transcript (newest first) and ignores non-hook records.
    #[test]
    fn hook_activity_rows_from_open_sessions() {
        use crate::state::OpenSession;
        let lines = [
            r#"{"type":"attachment","attachment":{"type":"hook_success","hookName":"fmt"},"sessionId":"s1","uuid":"h1","timestamp":"2026-11-25T10:00:09.000Z"}"#,
            r#"{"type":"system","subtype":"stop_hook_summary","hookCount":3,"sessionId":"s1","uuid":"h2","timestamp":"2026-11-25T10:00:10.000Z"}"#,
            r#"{"type":"user","sessionId":"s1","uuid":"u1","message":{"role":"user","content":"hi"}}"#,
        ];
        let bytes: Vec<u8> = lines
            .iter()
            .flat_map(|l| l.as_bytes().iter().copied().chain(std::iter::once(b'\n')))
            .collect();
        let mut state = AigState::default();
        state.open_sessions.push(OpenSession {
            summary: aig_core::SessionSummary {
                title: "test session".into(),
                ..Default::default()
            },
            entries: aig_core::sessions::parse_transcript_bytes(&bytes),
            ..Default::default()
        });
        let rows = hook_activity_rows(&state);
        assert_eq!(rows.len(), 2);
        // Walked backwards: the newest record (stop_hook_summary) first.
        assert_eq!(rows[0].activity.kind, "stop_hook_summary");
        assert_eq!(rows[0].time, "2026-11-25 10:00");
        assert_eq!(rows[0].session, "test session");
        assert_eq!(rows[1].activity.kind, "hook_success");
        assert_eq!(rows[1].activity.name.as_deref(), Some("fmt"));
    }

    /// Statusline preview plumbing: captures stdout, reports non-zero
    /// exits, enforces the timeout, and strips ANSI colors. Quick commands
    /// get a generous deadline (the suite spawns dozens of processes in
    /// parallel); the timeout case proves the bound still fires. The
    /// snippets are platform-native: the runner spawns cmd /C on Windows,
    /// sh -c elsewhere.
    #[test]
    fn statusline_runner_and_ansi_strip() {
        let slow = std::time::Duration::from_secs(60);
        if cfg!(windows) {
            let out = run_command_with_timeout("echo hi", "{}", slow, "test").unwrap();
            assert_eq!(out.trim(), "hi");

            let err = run_command_with_timeout("exit 3", "{}", slow, "test").unwrap_err();
            assert!(err.contains("exit"), "{err}");

            // 61 one-second ping replies stand in for `sleep 60`.
            let err = run_command_with_timeout(
                "ping -n 61 127.0.0.1",
                "{}",
                std::time::Duration::from_secs(1),
                "test",
            )
            .unwrap_err();
            assert!(err.contains("timed out"), "{err}");
        } else {
            let out = run_command_with_timeout("printf hi", "{}", slow, "test").unwrap();
            assert_eq!(out.trim(), "hi");

            let err =
                run_command_with_timeout("echo boom >&2; exit 3", "{}", slow, "test").unwrap_err();
            assert!(err.contains("exit") && err.contains("boom"), "{err}");

            let err = run_command_with_timeout(
                "sleep 60",
                "{}",
                std::time::Duration::from_secs(1),
                "test",
            )
            .unwrap_err();
            assert!(err.contains("timed out"), "{err}");
        }
        assert_eq!(strip_ansi("\x1b[32mok\x1b[0m plain"), "ok plain");
        assert_eq!(strip_ansi("no escapes"), "no escapes");
    }

    /// The Hooks tab renders end to end with configured hooks, activity
    /// rows and a statusline present.
    #[test]
    fn hooks_tab_renders_with_activity() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let mut state = AigState {
            config: aig_core::ConfigSnapshot {
                settings: serde_json::json!({
                    "statusLine": { "type": "command", "command": "echo ok", "padding": 0 }
                }),
                ..Default::default()
            },
            ..Default::default()
        };
        state.ecosystem.hooks.push(aig_core::HookInfo {
            event: "PreToolUse".into(),
            matcher: "Bash".into(),
            command: "echo hook".into(),
        });
        let lines = [
            r#"{"type":"system","subtype":"stop_hook_summary","hookCount":1,"hookInfos":[{"command":"run-stop.sh","durationMs":1509}],"sessionId":"s1","uuid":"h1","timestamp":"2026-11-25T10:00:10.000Z"}"#,
            r#"{"type":"attachment","attachment":{"type":"hook_success","hookName":"my-hook","hookEvent":"SessionStart","command":"launcher.py","durationMs":663,"exitCode":0,"stdout":"did things\n","stderr":"noise on stderr\n"},"sessionId":"s1","uuid":"h2","timestamp":"2026-11-25T10:00:09.000Z"}"#,
            "\n",
        ];
        let bytes: Vec<u8> = lines
            .iter()
            .flat_map(|l| l.as_bytes().iter().copied().chain(std::iter::once(b'\n')))
            .collect();
        state.open_sessions.push(crate::state::OpenSession {
            summary: aig_core::SessionSummary {
                title: "t".into(),
                ..Default::default()
            },
            entries: aig_core::sessions::parse_transcript_bytes(&bytes),
            ..Default::default()
        });

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                hooks(&mut state, ui, &theme);
            });
        });
        assert_eq!(hook_activity_rows(&state).len(), 2);
        // Enriched extraction: event, duration, exit code, captured
        // output all survive into the rows the tab renders.
        let enriched = &hook_activity_rows(&state)[0].activity;
        assert_eq!(enriched.hook_event.as_deref(), Some("SessionStart"));
        assert_eq!(enriched.duration_ms, Some(663));
        assert_eq!(enriched.exit_code, Some(0));
        assert_eq!(enriched.stdout.as_deref(), Some("did things\n"));
        let summary = &hook_activity_rows(&state)[1].activity;
        assert_eq!(summary.command.as_deref(), Some("run-stop.sh"));
        assert_eq!(summary.duration_ms, Some(1509));
    }
}
