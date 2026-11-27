//! The Ecosystem Inspector (Preferences window): everything claude-cli has
//! configured — models, skills, MCP servers, plugins, commands, subagents,
//! hooks, settings — with an editor for the user settings file.

use egui::RichText;

use aig_render::Theme;

use crate::state::{AigState, SettingsEditor};

const TABS: &[&str] = &[
    "Models",
    "Skills",
    "MCP",
    "Plugins",
    "Commands",
    "Subagents",
    "Hooks",
    "Settings",
    "Theme",
    "About",
];

pub fn show(state: &mut AigState, ctx: &egui::Context, theme: &Theme) {
    let mut open = state.show_prefs;
    egui::Window::new("Preferences — Ecosystem Inspector")
        .open(&mut open)
        // Static size: identical for every tab; per-tab content scrolls.
        .fixed_size([780.0, 560.0])
        .show(ctx, |ui| {
            egui::ScrollArea::horizontal().show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, tab) in TABS.iter().enumerate() {
                        if ui
                            .selectable_label(state.prefs_tab == i, RichText::new(*tab).small())
                            .clicked()
                        {
                            state.prefs_tab = i;
                        }
                    }
                });
            });
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| match state.prefs_tab {
                0 => models(state, ui, theme),
                1 => skills(state, ui, theme),
                2 => mcp(state, ui, theme),
                3 => plugins(state, ui, theme),
                4 => commands(state, ui, theme),
                5 => subagents(state, ui, theme),
                6 => hooks(state, ui, theme),
                7 => settings(state, ui, theme),
                8 => theme_tab(state, ui, theme),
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
    ui.label(
        RichText::new("Themes apply instantly. The palette (Ctrl+K) also has a dark/light toggle.")
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(6.0);
    for pref in aig_render::BUILTIN_THEMES {
        let t = pref.theme();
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
                    ui.strong(t.name);
                    // Mini preview: panel, text, accent, bubble colors.
                    for (color, h) in [
                        (t.bg, 22.0),
                        (t.sidebar, 22.0),
                        (t.user_bubble, 22.0),
                        (t.assistant_bubble, 22.0),
                        (t.accent, 22.0),
                        (t.success, 22.0),
                    ] {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::new(h, 14.0), egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(3), color);
                    }
                    if t.dark {
                        ui.label(RichText::new("dark").small().color(theme.text_faint));
                    } else {
                        ui.label(RichText::new("light").small().color(theme.text_faint));
                    }
                });
            })
            .response
            .interact(egui::Sense::click())
            .clicked();
        if clicked {
            state.theme_pref = *pref;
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

fn empty(theme: &Theme, ui: &mut egui::Ui, what: &str) {
    ui.label(RichText::new(format!("No {what} found.")).color(theme.text_faint));
}

// --- tabs -------------------------------------------------------------------

fn models(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    match &state.config.model {
        Some(m) => {
            card(theme, ui, |ui| {
                ui.label(
                    RichText::new("Effective model")
                        .color(theme.text_dim)
                        .small(),
                );
                ui.label(RichText::new(&m.id).strong().color(theme.text).size(18.0));
                ui.label(
                    RichText::new(format!("resolved from: {}", m.source.label()))
                        .small()
                        .color(theme.text_faint),
                );
                if let Some(url) = &m.base_url {
                    ui.label(
                        RichText::new(format!("custom endpoint: {url}"))
                            .small()
                            .color(theme.accent),
                    );
                }
                if m.has_auth_token {
                    ui.label(
                        RichText::new("auth token: present (from environment)")
                            .small()
                            .color(theme.text_faint),
                    );
                }
                if let Some(sfm) = &m.small_fast_model {
                    ui.label(
                        RichText::new(format!("small/fast model: {sfm}"))
                            .small()
                            .color(theme.text_faint),
                    );
                }
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new("Note: the model actually used by a live session is reported by the session's init message and shown in the session view.")
                    .small()
                    .color(theme.text_faint),
            );
        }
        None => {
            ui.label(
                RichText::new("No model override found — claude-cli will use its default.")
                    .color(theme.text_dim),
            );
            ui.label(
                RichText::new("Sources checked: ANTHROPIC_MODEL, CLAUDE_CODE_USE_BEDROCK/VERTEX, settings.json \"model\"")
                    .small()
                    .color(theme.text_faint),
            );
        }
    }
    ui.add_space(8.0);
    ui.label(
        RichText::new("Models seen in your sessions")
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
        empty(theme, ui, "models in sessions");
    } else {
        for m in seen {
            ui.label(RichText::new(format!("· {m}")).color(theme.text));
        }
    }
}

fn skills(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let skills = state.ecosystem.skills.clone();
    if skills.is_empty() {
        return empty(theme, ui, "skills");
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
            });
            ui.label(RichText::new(&s.description).small().color(theme.text_dim));
            ui.label(
                RichText::new(s.path.display().to_string())
                    .small()
                    .color(theme.text_faint),
            );
        });
        ui.add_space(4.0);
    }
}

fn mcp(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let servers = state.ecosystem.mcp.clone();
    if servers.is_empty() {
        return empty(theme, ui, "MCP servers");
    }
    for s in &servers {
        card(theme, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(&s.name).strong().color(theme.text));
                ui.label(
                    RichText::new(format!("[{} · {}]", s.transport, s.source.label()))
                        .small()
                        .color(theme.accent),
                );
            });
            ui.label(
                RichText::new(&s.endpoint)
                    .monospace()
                    .small()
                    .color(theme.text_dim),
            );
        });
        ui.add_space(4.0);
    }
    ui.label(
        RichText::new("Live connection status is shown for sessions you start from the GUI (from the init message).")
            .small()
            .color(theme.text_faint),
    );
}

fn plugins(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let plugins = state.ecosystem.plugins.clone();
    if plugins.is_empty() {
        return empty(theme, ui, "plugins");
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
    let cmds = state.ecosystem.commands.clone();
    if cmds.is_empty() {
        return empty(theme, ui, "custom commands");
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
        RichText::new("Built-in slash commands are listed by the CLI in live sessions.")
            .small()
            .color(theme.text_faint),
    );
}

fn subagents(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let agents = state.ecosystem.subagents.clone();
    if agents.is_empty() {
        return empty(theme, ui, "subagents");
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
    let hooks = state.ecosystem.hooks.clone();
    if hooks.is_empty() {
        return empty(theme, ui, "hooks");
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

fn settings(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    if state.settings_editor.is_some() {
        let outcome = {
            let Some(editor) = state.settings_editor.as_mut() else {
                return;
            };
            settings_editor_ui(ui, theme, &state.paths, editor)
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
        RichText::new("Merged effective settings (user + project + local).")
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(4.0);
    let text = serde_json::to_string_pretty(&state.config.settings).unwrap_or_else(|_| "{}".into());
    aig_render::code::code_block(ui, theme, &text, "json", false);

    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button("Edit user settings…").clicked() {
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
) -> EditorOutcome {
    let mut outcome = EditorOutcome::None;
    ui.label(
        RichText::new(format!(
            "Editing {}  —  the previous version is backed up to settings.json.bak on save",
            paths.user_settings().display()
        ))
        .small()
        .color(theme.text_faint),
    );
    ui.add_space(4.0);

    let validation = match serde_json::from_str::<serde_json::Value>(&editor.draft) {
        Err(e) => Some(format!("invalid JSON: {e}")),
        Ok(v) if !v.is_object() => Some("settings must be a JSON object".to_string()),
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
                ui.label(RichText::new("unchanged").small().color(theme.text_faint));
            }
        }
    });
    ui.horizontal(|ui| {
        let can_save = validation.is_none() && changed;
        if ui
            .add_enabled(can_save, egui::Button::new("Save"))
            .clicked()
        {
            match aig_core::config::write_user_settings(paths, &editor.draft) {
                Err(e) => editor.save_error = Some(e),
                Ok(()) => outcome = EditorOutcome::Saved,
            }
        }
        if ui.button("Cancel").clicked() {
            outcome = EditorOutcome::Cancelled;
        }
        if changed && ui.button("Reset draft").clicked() {
            editor.draft.clone_from(&editor.original);
        }
    });
    if let Some(err) = editor.save_error.take() {
        ui.label(RichText::new(err).small().color(theme.warning));
    }
    outcome
}

fn about(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    card(theme, ui, |ui| {
        ui.label(RichText::new("AIG").strong().size(18.0).color(theme.text));
        ui.label(RichText::new(env!("CARGO_PKG_VERSION")).color(theme.text_dim));
        ui.add_space(6.0);
        ui.label(
            RichText::new(if state.claude_found {
                "claude CLI: found"
            } else {
                "claude CLI: NOT found on PATH"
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
        ui.add_space(6.0);
        ui.label(
            RichText::new("Data locations")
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

    /// The preferences window must keep the same size on every tab (fixed
    /// size, content scrolls), and every tab must render headlessly.
    #[test]
    fn prefs_window_size_is_static_across_tabs() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);

        let window_id = egui::Id::new("Preferences — Ecosystem Inspector");
        let mut state = AigState {
            show_prefs: true,
            ..Default::default()
        };

        let window_rect = |ctx: &egui::Context| {
            ctx.memory(|m| m.area_rect(window_id))
                .expect("prefs window has no area state")
        };

        let mut sizes: Vec<egui::Rect> = Vec::new();
        for tab in 0..TABS.len() {
            state.prefs_tab = tab;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(&mut state, ctx, &theme);
            });
            sizes.push(window_rect(&ctx));
            assert!(state.show_prefs, "window closed itself on tab {tab}");
        }

        // Run one extra frame on each tab to let auto-size settle, then all
        // rects must still be identical.
        for tab in 0..TABS.len() {
            state.prefs_tab = tab;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(&mut state, ctx, &theme);
            });
            assert_eq!(
                window_rect(&ctx),
                sizes[tab],
                "prefs window resized on tab {tab} ({})",
                TABS[tab]
            );
        }

        // Theme tab is present and selectable themes don't panic when chosen.
        state.prefs_tab = 8;
        for pref in aig_render::BUILTIN_THEMES {
            state.theme_pref = *pref;
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                show(&mut state, ctx, &theme);
            });
        }
    }
}
