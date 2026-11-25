//! The Ecosystem Inspector (Preferences window): everything claude-cli has
//! configured — models, skills, MCP servers, plugins, commands, subagents,
//! hooks, settings — all read-only.

use egui::RichText;

use aig_render::Theme;

use crate::state::AigState;

const TABS: &[&str] = &[
    "Models",
    "Skills",
    "MCP",
    "Plugins",
    "Commands",
    "Subagents",
    "Hooks",
    "Settings",
    "About",
];

pub fn show(state: &mut AigState, ctx: &egui::Context, theme: &Theme) {
    let mut open = state.show_prefs;
    egui::Window::new("Preferences — Ecosystem Inspector")
        .open(&mut open)
        .default_size([720.0, 520.0])
        .min_width(560.0)
        .show(ctx, |ui| {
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
                _ => about(state, ui, theme),
            });
        });
    state.show_prefs = open;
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
                ui.label(RichText::new("Effective model").color(theme.text_dim).small());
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
    ui.label(RichText::new("Models seen in your sessions").color(theme.text_dim).small());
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
            ui.label(RichText::new(format!("/{}", c.name)).strong().color(theme.text));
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
    ui.label(
        RichText::new("Merged effective settings (user + project + local). Read-only for now; the validated editor ships in Phase 5.")
            .small()
            .color(theme.text_faint),
    );
    ui.add_space(4.0);
    let text = serde_json::to_string_pretty(&state.config.settings)
        .unwrap_or_else(|_| "{}".into());
    aig_render::code::code_block(ui, theme, &text, "json", false);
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
            .color(if state.claude_found { theme.success } else { theme.warning }),
        );
        if let Some(v) = &state.claude_version {
            ui.label(RichText::new(v).small().color(theme.text_dim));
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Data locations").small().color(theme.text_dim));
        for p in [
            state.paths.user_dir.clone(),
            state.paths.projects_dir.clone(),
            state.paths.state_file.clone(),
        ] {
            ui.label(RichText::new(p.display().to_string()).small().color(theme.text_faint));
        }
    });
}
