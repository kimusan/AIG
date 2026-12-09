//! Left sidebar: project-grouped session browser.

use egui::RichText;

use aig_core::{ProjectInfo, SessionSummary};
use aig_render::Theme;

use crate::state::AigState;

pub fn show(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    ui.horizontal(|ui| {
        if ui
            .selectable_label(
                !state.search_mode,
                RichText::new("Sessions").small().strong(),
            )
            .clicked()
        {
            state.search_mode = false;
        }
        if ui
            .selectable_label(state.search_mode, RichText::new("Search").small().strong())
            .clicked()
        {
            state.search_mode = true;
        }
    });
    ui.add_space(4.0);

    if state.search_mode {
        search_panel(state, ui, theme);
        return;
    }

    let mut clicked: Option<SessionSummary> = None;
    let active_session_id: Option<String> = state
        .active_session
        .and_then(|i| state.open_sessions.get(i))
        .map(|s| s.summary.session_id.clone());
    // Session ids that gathered attention while out of view (open sessions
    // in attach mode, or live chats resumed from them).
    let attention_ids: std::collections::HashSet<String> = state
        .open_sessions
        .iter()
        .filter(|s| s.needs_attention)
        .map(|s| s.summary.session_id.clone())
        .chain(
            state
                .chats
                .iter()
                .filter(|c| c.needs_attention)
                .filter_map(|c| c.session_id.clone()),
        )
        .collect();
    let default_open = state.index.projects.len() <= 5;

    egui::ScrollArea::vertical().show(ui, |ui| {
        if state.index.projects.is_empty() {
            ui.add_space(12.0);
            ui.label(
                RichText::new("No sessions found.")
                    .color(theme.text_dim)
                    .weak(),
            );
            ui.label(
                RichText::new(format!(
                    "Looked in:\n{}",
                    state.paths.projects_dir.display()
                ))
                .small()
                .color(theme.text_faint),
            );
            return;
        }
        for project in &state.index.projects {
            project_group(
                ui,
                theme,
                project,
                default_open,
                &active_session_id,
                &attention_ids,
                &mut clicked,
            );
        }
    });

    if let Some(session) = clicked {
        state.open_session(session);
    }
}

fn search_panel(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let mut run = false;
    ui.horizontal(|ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut state.search_query)
                .hint_text("Search all sessions…")
                .desired_width(ui.available_width() - 80.0),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            run = true;
        }
        if ui.button("Find").clicked() {
            run = true;
        }
    });

    // Filters. Changing any of them re-runs the search (when there is a
    // query), the same way pressing Find does.
    let mut picked: Option<(&str, Option<String>)> = None; // (which, value)
    egui::Grid::new("search_filters")
        .num_columns(2)
        .spacing([6.0, 3.0])
        .show(ui, |ui| {
            ui.label(RichText::new("In").small().color(theme.text_faint));
            let project_label = state
                .search_filter_project
                .as_deref()
                .map(shorten_path)
                .unwrap_or_else(|| "All projects".into());
            egui::ComboBox::from_id_salt("search_filter_project")
                .selected_text(RichText::new(project_label).small())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(state.search_filter_project.is_none(), "All projects")
                        .clicked()
                    {
                        picked = Some(("project", None));
                    }
                    for p in &state.index.projects {
                        let path = p.path.to_string_lossy().into_owned();
                        let selected =
                            state.search_filter_project.as_deref() == Some(path.as_str());
                        if ui.selectable_label(selected, shorten_path(&path)).clicked() {
                            picked = Some(("project", Some(path)));
                        }
                    }
                });
            ui.end_row();

            ui.label(RichText::new("From").small().color(theme.text_faint));
            let role_label = state
                .search_filter_role
                .clone()
                .unwrap_or_else(|| "Any role".into());
            egui::ComboBox::from_id_salt("search_filter_role")
                .selected_text(RichText::new(role_label).small())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (value, label) in [
                        (None, "Any role"),
                        (Some("user"), "user"),
                        (Some("assistant"), "assistant"),
                        (Some("tool"), "tool"),
                    ] {
                        let selected = state.search_filter_role.as_deref() == value;
                        if ui.selectable_label(selected, label).clicked() {
                            picked = Some(("role", value.map(str::to_string)));
                        }
                    }
                });
            ui.end_row();

            let models: std::collections::BTreeSet<String> = state
                .index
                .projects
                .iter()
                .flat_map(|p| p.sessions.iter())
                .flat_map(|s| s.models.iter().cloned())
                .collect();
            if !models.is_empty() {
                ui.label(RichText::new("Model").small().color(theme.text_faint));
                let model_label = state
                    .search_filter_model
                    .clone()
                    .unwrap_or_else(|| "Any model".into());
                egui::ComboBox::from_id_salt("search_filter_model")
                    .selected_text(RichText::new(model_label).small())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(state.search_filter_model.is_none(), "Any model")
                            .clicked()
                        {
                            picked = Some(("model", None));
                        }
                        for m in &models {
                            let selected = state.search_filter_model.as_deref() == Some(m.as_str());
                            if ui.selectable_label(selected, m).clicked() {
                                picked = Some(("model", Some(m.clone())));
                            }
                        }
                    });
                ui.end_row();
            }

            ui.label(RichText::new("When").small().color(theme.text_faint));
            egui::ComboBox::from_id_salt("search_filter_date")
                .selected_text(
                    RichText::new(
                        crate::state::DATE_PRESETS[state
                            .search_date_preset
                            .min(crate::state::DATE_PRESETS.len() - 1)],
                    )
                    .small(),
                )
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (i, label) in crate::state::DATE_PRESETS.iter().enumerate() {
                        if ui
                            .selectable_label(state.search_date_preset == i, *label)
                            .clicked()
                        {
                            state.search_date_preset = i;
                            run = true;
                        }
                    }
                });
            ui.end_row();
        });
    if let Some((which, value)) = picked {
        match which {
            "project" => state.search_filter_project = value,
            "role" => state.search_filter_role = value,
            "model" => state.search_filter_model = value,
            _ => {}
        }
        run = true;
    }
    if run && !state.search_query.trim().is_empty() {
        state.run_search();
    }

    let mut clicked: Option<(SessionSummary, String)> = None;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.set_width(ui.available_width());
        if state.search_results.is_empty() {
            ui.add_space(8.0);
            ui.label(
                RichText::new(if state.search_query.trim().is_empty() {
                    "Type a query and press Enter."
                } else if state.search_pending {
                    "Searching…"
                } else if state.search_results.is_empty() {
                    "No matches."
                } else {
                    ""
                })
                .small()
                .color(theme.text_faint),
            );
        }
        for hit in &state.search_results {
            egui::Frame::new()
                .fill(theme.tool_card)
                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                .inner_margin(egui::Margin::same(6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("[{}]", hit.role))
                                .small()
                                .color(theme.accent),
                        );
                        ui.label(
                            RichText::new(truncate(&hit.session.title, 30))
                                .small()
                                .color(theme.text),
                        );
                    });
                    let resp = ui.add(
                        egui::Label::new(RichText::new(&hit.snippet).small().color(theme.text_dim))
                            .wrap(),
                    );
                    if resp.interact(egui::Sense::click()).clicked() {
                        clicked = Some((hit.session.clone(), hit.entry_uuid.clone()));
                    }
                });
            ui.add_space(3.0);
        }
    });
    if let Some((session, uuid)) = clicked {
        state.open_session_and_jump(session, uuid);
    }
}

fn project_group(
    ui: &mut egui::Ui,
    theme: &Theme,
    project: &ProjectInfo,
    default_open: bool,
    active_session_id: &Option<String>,
    attention_ids: &std::collections::HashSet<String>,
    clicked: &mut Option<SessionSummary>,
) {
    let header = format!(
        "{}  ({})",
        shorten_path(&project.path.to_string_lossy()),
        project.sessions.len()
    );
    egui::CollapsingHeader::new(RichText::new(header).color(theme.text_dim).strong())
        .id_salt(&project.dir_name)
        .default_open(default_open)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for session in &project.sessions {
                session_row(
                    ui,
                    theme,
                    session,
                    active_session_id,
                    attention_ids,
                    clicked,
                );
            }
        });
}

fn session_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    session: &SessionSummary,
    active_session_id: &Option<String>,
    attention_ids: &std::collections::HashSet<String>,
    clicked: &mut Option<SessionSummary>,
) {
    let selected = active_session_id.as_deref() == Some(session.session_id.as_str());

    let title = truncate(&session.title, 44);
    let when = session
        .last_timestamp
        .as_deref()
        .and_then(|t| t.get(..16))
        .unwrap_or("?")
        .to_string();

    let resp = ui.add_sized(
        [ui.available_width(), 0.0],
        egui::Button::selectable(
            selected,
            egui::RichText::new(title).color(if selected { theme.bg } else { theme.text }),
        ),
    );
    if resp.clicked() {
        *clicked = Some(session.clone());
    }
    resp.on_hover_text(format!(
        "{}\n{}\n{} · {} lines · {}",
        session.title,
        session.file_path.display(),
        session
            .models
            .first()
            .map(String::as_str)
            .unwrap_or("unknown model"),
        session.line_count,
        humansize(session.size_bytes),
    ));
    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
        ui.label(RichText::new(when).small().color(if selected {
            theme.text_dim
        } else {
            theme.text_faint
        }));
        if session.is_live() {
            ui.label(RichText::new("● live").small().color(theme.live));
        } else if attention_ids.contains(&session.session_id) {
            ui.label(RichText::new("● new").small().color(theme.warning))
                .on_hover_text("this session advanced while you were elsewhere");
        }
    });
}

fn shorten_path(p: &str) -> String {
    if let Some(home_tail) = p.strip_prefix(&home_prefix()) {
        format!("~{home_tail}")
    } else {
        p.to_string()
    }
}

fn home_prefix() -> String {
    directories::UserDirs::new()
        .map(|d| d.home_dir().to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        let t: String = s.chars().take(n.saturating_sub(1)).collect();
        format!("{t}…")
    }
}

fn humansize(bytes: u64) -> String {
    const K: f64 = 1024.0;
    let b = bytes as f64;
    if b >= K * K {
        format!("{:.1} MB", b / (K * K))
    } else if b >= K {
        format!("{:.0} KB", b / K)
    } else {
        format!("{bytes} B")
    }
}
