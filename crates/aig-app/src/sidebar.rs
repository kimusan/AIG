//! Left sidebar: project-grouped session browser.

use egui::RichText;

use aig_core::{ProjectInfo, SessionSummary};
use aig_render::Theme;

use crate::state::AigState;

/// What the sidebar's opencode section says below the session rows.
/// A scan in flight outranks a stale error: the previous scan's
/// "service could not be started" must not flash under the
/// already-synced session list while the next scan is demonstrably
/// running. (A transient scan failure keeps the session list — see
/// apply_opencode_scan — so its note used to appear under real
/// sessions and vanish with the next successful rescan.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OcSidebarNote {
    None,
    Scanning,
    Error,
}

fn oc_sidebar_note(state: &AigState) -> OcSidebarNote {
    if state.oc_scan_running {
        OcSidebarNote::Scanning
    } else if state.opencode_error.is_some() {
        OcSidebarNote::Error
    } else {
        OcSidebarNote::None
    }
}

pub fn show(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    // Index size footer at the bottom of the column, below the session
    // list. Reserved FIRST (panels take space before the scroll area
    // fills the rest), so it can never be pushed off-screen.
    egui::TopBottomPanel::bottom("sidebar_footer")
        .frame(egui::Frame::NONE)
        .show_inside(ui, |ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new(&state.index_status)
                    .small()
                    .color(theme.text_faint),
            );
        });
    ui.horizontal(|ui| {
        if ui
            .selectable_label(
                !state.search_mode,
                RichText::new(t.sidebar_sessions).small().strong(),
            )
            .clicked()
        {
            state.search_mode = false;
        }
        if ui
            .selectable_label(
                state.search_mode,
                RichText::new(t.sidebar_search).small().strong(),
            )
            .clicked()
        {
            state.search_mode = true;
        }
        // Manual index refresh, icon-only, flush right (it's the only
        // control in the sessions column header).
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let btn = ui.button("⟳").on_hover_text(t.refresh);
            crate::app::a11y_name(&btn, t.refresh);
            if btn.clicked() {
                state.refresh();
            }
        });
    });
    ui.add_space(4.0);

    if state.search_mode {
        search_panel(state, ui, theme);
        return;
    }

    let mut events = RowEvents::default();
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
            let t = state.t();
            ui.add_space(12.0);
            ui.label(
                RichText::new(t.no_sessions_found)
                    .color(theme.text_dim)
                    .weak(),
            );
            ui.label(
                RichText::new(t.looked_in(&state.paths.projects_dir.display().to_string()))
                    .small()
                    .color(theme.text_faint),
            );
            return;
        }
        let ctx = SidebarCtx {
            theme,
            t: state.t(),
            default_open,
            active_session_id: &active_session_id,
            attention_ids: &attention_ids,
        };
        for project in &state.index.projects {
            project_group(ui, &ctx, project, &mut events);
        }

        // opencode backend (§15): the same rows below a section label.
        // Empty + no note = opencode simply isn't installed/running;
        // nothing to show — except while a scan is still looking: the
        // first scan of a fresh start takes seconds (service boot),
        // and an empty section must read "looking", not "nothing".
        let note = oc_sidebar_note(state);
        let oc_scanning = state.oc_scan_running && state.opencode_projects.is_empty();
        if !state.opencode_projects.is_empty() || note != OcSidebarNote::None {
            ui.add_space(8.0);
            ui.label(
                RichText::new(t.opencode_section)
                    .small()
                    .strong()
                    .color(theme.text_dim),
            );
            ui.separator();
            for project in &state.opencode_projects {
                project_group(ui, &ctx, project, &mut events);
            }
            if oc_scanning {
                // egui spinners don't drive frames themselves; keep the
                // animation ticking while the scan runs (bounded — it
                // ends when the scan lands).
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(100));
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(t.oc_scanning).small().color(theme.text_faint));
                });
            }
            // A scan in flight outranks the previous scan's error: the
            // stale "service could not be started" must not flash
            // under the already-synced session list (oc_sidebar_note).
            if note == OcSidebarNote::Error {
                if let Some(err) = &state.opencode_error {
                    // Actionable notes for the known causes (missing CLI,
                    // service that wouldn't start); raw detail otherwise.
                    let text = match crate::i18n::oc_error_kind(err) {
                        crate::i18n::OcErrorKind::CliMissing => t.oc_cli_missing(),
                        crate::i18n::OcErrorKind::CliTooOld => t.oc_cli_too_old(),
                        crate::i18n::OcErrorKind::ServiceFailed => t.oc_service_failed(),
                        // Live-chat failure classes can't happen on a scan;
                        // if one ever does, the raw detail is the best note.
                        crate::i18n::OcErrorKind::PayloadTooLarge
                        | crate::i18n::OcErrorKind::RateLimited
                        | crate::i18n::OcErrorKind::Raw => t.opencode_scan_failed(err),
                    };
                    ui.label(RichText::new(text).small().color(theme.text_faint));
                }
            }
        }
    });

    if let Some(session) = events.clicked {
        state.open_session(session);
    }
    if let Some(session) = events.delete_requested {
        state.delete_confirm = Some(session);
    }
}

fn search_panel(state: &mut AigState, ui: &mut egui::Ui, theme: &Theme) {
    let t = state.t();
    let mut run = false;
    ui.horizontal(|ui| {
        let resp = ui.add(
            egui::TextEdit::singleline(&mut state.search_query)
                .hint_text(t.search_hint)
                .desired_width(ui.available_width() - 80.0),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            run = true;
        }
        if ui.button(t.find).clicked() {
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
            ui.label(RichText::new(t.filter_in).small().color(theme.text_faint));
            let project_label = state
                .search_filter_project
                .as_deref()
                .map(shorten_path)
                .unwrap_or_else(|| t.all_projects.into());
            egui::ComboBox::from_id_salt("search_filter_project")
                .selected_text(RichText::new(project_label).small())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(state.search_filter_project.is_none(), t.all_projects)
                        .clicked()
                    {
                        picked = Some(("project", None));
                    }
                    // Both backends' projects (claude file scan +
                    // opencode service scan) are filterable — opencode
                    // sessions index their project path the same way.
                    for p in state
                        .index
                        .projects
                        .iter()
                        .chain(state.opencode_projects.iter())
                    {
                        let path = p.path.to_string_lossy().into_owned();
                        let selected =
                            state.search_filter_project.as_deref() == Some(path.as_str());
                        if ui.selectable_label(selected, shorten_path(&path)).clicked() {
                            picked = Some(("project", Some(path)));
                        }
                    }
                });
            ui.end_row();

            ui.label(RichText::new(t.filter_from).small().color(theme.text_faint));
            let role_label = state
                .search_filter_role
                .clone()
                .unwrap_or_else(|| t.any_role.into());
            egui::ComboBox::from_id_salt("search_filter_role")
                .selected_text(RichText::new(role_label).small())
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (value, label) in [
                        (None, t.any_role),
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
                ui.label(
                    RichText::new(t.filter_model)
                        .small()
                        .color(theme.text_faint),
                );
                let model_label = state
                    .search_filter_model
                    .clone()
                    .unwrap_or_else(|| t.any_model.into());
                egui::ComboBox::from_id_salt("search_filter_model")
                    .selected_text(RichText::new(model_label).small())
                    .width(ui.available_width())
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_label(state.search_filter_model.is_none(), t.any_model)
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

            ui.label(RichText::new(t.filter_when).small().color(theme.text_faint));
            let presets = t.date_presets;
            egui::ComboBox::from_id_salt("search_filter_date")
                .selected_text(
                    RichText::new(presets[state.search_date_preset.min(presets.len() - 1)]).small(),
                )
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    for (i, label) in presets.iter().enumerate() {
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
            let t = state.t();
            ui.add_space(8.0);
            ui.label(
                RichText::new(if state.search_query.trim().is_empty() {
                    t.type_a_query
                } else if state.search_pending {
                    t.searching
                } else {
                    t.no_matches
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
                        // Hits mix both backends in one list: every hit
                        // carries its backend's brand chip (same tag
                        // the sidebar rows use).
                        backend_chip(ui, theme, t, hit.session.backend);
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

/// Read-only context shared by every project group and session row:
/// theme, strings, which session is selected, which gathered
/// attention, and whether groups default open.
struct SidebarCtx<'a> {
    theme: &'a Theme,
    t: &'static crate::i18n::Strings,
    default_open: bool,
    active_session_id: &'a Option<String>,
    attention_ids: &'a std::collections::HashSet<String>,
}

/// Row events bubbled up from the session rows: an open click and a
/// delete request (right-click menu).
#[derive(Default)]
struct RowEvents {
    clicked: Option<SessionSummary>,
    delete_requested: Option<SessionSummary>,
}

fn project_group(
    ui: &mut egui::Ui,
    ctx: &SidebarCtx<'_>,
    project: &ProjectInfo,
    events: &mut RowEvents,
) {
    let theme = ctx.theme;
    let header = format!(
        "{}  ({})",
        shorten_path(&project.path.to_string_lossy()),
        project.sessions.len()
    );
    egui::CollapsingHeader::new(RichText::new(header).color(theme.text_dim).strong())
        .id_salt(&project.dir_name)
        .default_open(ctx.default_open)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for session in &project.sessions {
                session_row(ui, ctx, session, events);
            }
        });
}

/// A small colored brand tag identifying which backend a session
/// belongs to — claude and opencode rows are otherwise identical, and
/// in mixed lists (search results) there isn't even a section header
/// to go by.
fn backend_chip(
    ui: &mut egui::Ui,
    theme: &Theme,
    t: &crate::i18n::Strings,
    backend: aig_core::Backend,
) {
    let (label, color) = match backend {
        aig_core::Backend::Opencode => (t.opencode_section, theme.success),
        aig_core::Backend::Claude => (t.backend_claude, theme.accent),
    };
    ui.label(
        RichText::new(label)
            .small()
            .monospace()
            .strong()
            .color(color),
    );
}

fn session_row(
    ui: &mut egui::Ui,
    ctx: &SidebarCtx<'_>,
    session: &SessionSummary,
    events: &mut RowEvents,
) {
    let theme = ctx.theme;
    let t = ctx.t;
    let selected = ctx.active_session_id.as_deref() == Some(session.session_id.as_str());

    let title = truncate(&session.title, 44);
    let when = session
        .last_timestamp
        .as_deref()
        .and_then(|t| t.get(..16))
        .unwrap_or("?")
        .to_string();

    // Brand chip first on the row: claude and opencode sessions are
    // otherwise pixel-identical, and the section header alone wasn't
    // clear enough to tell them apart at a glance.
    backend_chip(ui, theme, t, session.backend);
    // Selected rows fill with the theme's selection color
    // (`accent_dim` — dark brown in Midnight, dim in every dark
    // theme), so the text stays `theme.text`: the old "background
    // color" choice rendered near-black on that fill and was
    // unreadable. `row_text_contrast` guards the invariant.
    let resp = ui.add_sized(
        [ui.available_width(), 0.0],
        egui::Button::selectable(selected, egui::RichText::new(title).color(theme.text)),
    );
    if resp.clicked() {
        events.clicked = Some(session.clone());
    }
    // Right-click: delete (with confirmation in a dialog). Live sessions
    // — recently written, a CLI probably still owns them — get the
    // action disabled with the reason on hover.
    resp.context_menu(|ui| {
        let btn = ui.add_enabled(!session.is_live(), egui::Button::new(t.delete_session));
        if btn.clicked() {
            events.delete_requested = Some(session.clone());
            ui.close();
        }
        btn.on_disabled_hover_text(t.delete_live_refused);
    });
    resp.on_hover_text(
        t.session_hover(
            &session.title,
            &session.file_path.display().to_string(),
            session
                .models
                .first()
                .map(String::as_str)
                .unwrap_or_else(|| t.unknown_model()),
            session.line_count,
            &humansize(session.size_bytes),
        ),
    );
    ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
        // Same reasoning as the title: the selected row's fill is dim,
        // so the timestamp brightens to full text instead of staying
        // faint (which fell below readable contrast in Solarized Dark).
        ui.label(RichText::new(when).small().color(if selected {
            theme.text
        } else {
            theme.text_faint
        }));
        if session.is_live() {
            ui.label(RichText::new(t.live_badge).small().color(theme.live));
        } else if ctx.attention_ids.contains(&session.session_id) {
            ui.label(RichText::new(t.new_badge).small().color(theme.warning))
                .on_hover_text(t.hover_session_attention);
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

#[cfg(test)]
mod tests {
    use super::{oc_sidebar_note, AigState, OcSidebarNote};

    /// A scan in flight outranks the previous scan's error (field
    /// report: the stale "service could not be started" flashed under
    /// the already-synced session list between successful rescans).
    #[test]
    fn oc_sidebar_note_scanning_outranks_stale_error() {
        let mut state = AigState::new();
        assert_eq!(oc_sidebar_note(&state), OcSidebarNote::None);

        // A failed scan: the error note shows.
        state.opencode_error = Some("service did not come up".into());
        assert_eq!(oc_sidebar_note(&state), OcSidebarNote::Error);

        // The next scan starts: the error must not render while the
        // scan is demonstrably running.
        state.oc_scan_running = true;
        assert_eq!(
            oc_sidebar_note(&state),
            OcSidebarNote::Scanning,
            "a scan in flight outranks the stale error"
        );

        // Scan lands clean: no note at all.
        state.oc_scan_running = false;
        state.opencode_error = None;
        assert_eq!(oc_sidebar_note(&state), OcSidebarNote::None);
    }

    /// Selected session rows keep the app-wide selection look: the
    /// theme's `accent_dim` fill (egui's `selection.bg_fill`) with
    /// `theme.text` on top. Guard that invariant with a WCAG contrast
    /// ratio: the previous choice of `theme.bg` for the selected title
    /// was near-black on Midnight's dark-brown fill (~1.5:1) and
    /// unreadable in every dark theme. 3.0 is the WCAG bar for large
    /// text; Solarized Dark's muted palette sits just above it, and
    /// every other theme clears it comfortably.
    #[test]
    fn row_text_contrast() {
        fn lin(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        fn luminance(c: egui::Color32) -> f32 {
            let [r, g, b, _] = c.to_array();
            0.2126 * lin(r as f32 / 255.0)
                + 0.7152 * lin(g as f32 / 255.0)
                + 0.0722 * lin(b as f32 / 255.0)
        }
        fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
            let (la, lb) = (luminance(a), luminance(b));
            let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
            (hi + 0.05) / (lo + 0.05)
        }

        for pref in aig_render::BUILTIN_THEMES {
            let th = pref.theme();
            let ratio = contrast(th.text, th.accent_dim);
            assert!(
                ratio >= 3.0,
                "{}: selected-row text {:?} on selection fill {:?} is only {ratio:.2}:1",
                th.name,
                th.text,
                th.accent_dim
            );
        }
    }
}
