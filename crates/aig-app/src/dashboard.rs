//! Multi-project dashboard (roadmap items 27 + 29): offline usage
//! analytics aggregated from the session index — cost per day, tokens by
//! project, tool-usage histogram, and per-project cards.
//!
//! [`aggregate`] is a pure function over the index (unit-tested without a
//! UI); [`show`] renders the result with painter-drawn bars (no chart
//! dependency).

use aig_core::SessionIndex;
use aig_render::Theme;
use std::collections::BTreeMap;

/// Everything the dashboard shows, aggregated from the session index.
#[derive(Debug, Default, Clone)]
pub struct DashboardData {
    pub sessions: usize,
    pub projects: usize,
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub lines_added: u64,
    pub lines_removed: u64,
    /// `"YYYY-MM-DD"` → total cost that day (all projects merged).
    pub cost_by_day: BTreeMap<String, f64>,
    /// Per-project rollup, sorted by total cost (descending).
    pub project_rollups: Vec<ProjectRollup>,
    /// Tool name → total calls across all sessions (descending).
    pub tool_uses: Vec<(String, u64)>,
}

/// One project's rollup shown as a card.
#[derive(Debug, Default, Clone)]
pub struct ProjectRollup {
    /// Short display name (last path component).
    pub name: String,
    /// Full project path (hover).
    pub path: String,
    pub sessions: usize,
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Tasks still open (pending/in_progress) in the project's latest
    /// TodoWrite states, summed over sessions.
    pub open_todos: u64,
    /// Newest activity timestamp in the project (ISO string).
    pub last_activity: Option<String>,
}

/// Aggregate the whole session index into dashboard data.
pub fn aggregate(index: &SessionIndex) -> DashboardData {
    let mut data = DashboardData {
        projects: index.projects.len(),
        ..Default::default()
    };
    let mut tools: BTreeMap<String, u64> = BTreeMap::new();

    for project in &index.projects {
        data.sessions += project.sessions.len();
        let mut rollup = ProjectRollup {
            name: project
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| project.path.to_string_lossy().into_owned()),
            path: project.path.to_string_lossy().into_owned(),
            ..Default::default()
        };
        for session in &project.sessions {
            let stats = &session.stats;
            rollup.sessions += 1;
            rollup.cost_usd += stats.cost_usd;
            rollup.input_tokens += stats.input_tokens;
            rollup.output_tokens += stats.output_tokens;
            data.cost_usd += stats.cost_usd;
            data.input_tokens += stats.input_tokens;
            data.output_tokens += stats.output_tokens;
            data.lines_added += stats.lines_added;
            data.lines_removed += stats.lines_removed;
            for (day, cost) in &stats.cost_by_day {
                *data.cost_by_day.entry(day.clone()).or_default() += cost;
            }
            for (tool, count) in &stats.tool_uses {
                *tools.entry(tool.clone()).or_default() += count;
            }
            rollup.open_todos += stats.open_todos;
            if rollup
                .last_activity
                .as_ref()
                .is_none_or(|last| session.last_timestamp.as_deref() > Some(last.as_str()))
            {
                rollup.last_activity = session.last_timestamp.clone();
            }
        }
        data.project_rollups.push(rollup);
    }

    data.project_rollups
        .sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    let mut tools: Vec<(String, u64)> = tools.into_iter().collect();
    tools.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
    data.tool_uses = tools;
    data
}

/// Render the dashboard.
pub fn show(
    ui: &mut egui::Ui,
    theme: &Theme,
    index: &SessionIndex,
    t: &'static crate::i18n::Strings,
) {
    let data = aggregate(index);
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(8.0);
            ui.heading(t.dashboard);
            ui.label(
                egui::RichText::new(t.sessions_across(data.sessions, data.projects))
                    .color(theme.text_faint),
            );
            ui.add_space(8.0);

            totals_row(ui, theme, &data, t);
            ui.add_space(12.0);

            cost_per_day(ui, theme, &data, t);
            ui.add_space(12.0);

            tool_histogram(ui, theme, &data, t);
            ui.add_space(12.0);

            ui.heading(t.projects);
            project_cards(ui, theme, &data, t);
            ui.add_space(12.0);
        });
}

/// Headline numbers.
fn totals_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    data: &DashboardData,
    t: &'static crate::i18n::Strings,
) {
    egui::Frame::new()
        .fill(theme.panel)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                stat(ui, theme, t.stat_spend, &fmt_usd(data.cost_usd));
                stat(ui, theme, t.stat_tokens_in, &fmt_count(data.input_tokens));
                stat(ui, theme, t.stat_tokens_out, &fmt_count(data.output_tokens));
                stat(
                    ui,
                    theme,
                    t.stat_code_lines,
                    &t.code_lines(&fmt_count(data.lines_added), &fmt_count(data.lines_removed)),
                );
            });
        });
}

/// One big number with a caption, as a single two-line widget (a nested
/// `ui.vertical` would not participate in row wrapping and could overflow
/// narrow windows).
fn stat(ui: &mut egui::Ui, theme: &Theme, caption: &str, value: &str) {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        value,
        0.0,
        egui::text::TextFormat::simple(egui::FontId::proportional(18.0), theme.text),
    );
    job.append(
        "\n",
        0.0,
        egui::text::TextFormat::simple(
            egui::FontId::proportional(18.0),
            egui::Color32::TRANSPARENT,
        ),
    );
    job.append(
        caption,
        0.0,
        egui::text::TextFormat::simple(
            egui::TextStyle::Small.resolve(ui.style()),
            theme.text_faint,
        ),
    );
    ui.add(egui::Label::new(job));
    ui.add_space(16.0);
}

/// Cost per day as a painter-drawn vertical bar chart (most recent 30
/// days that have any cost).
fn cost_per_day(
    ui: &mut egui::Ui,
    theme: &Theme,
    data: &DashboardData,
    t: &'static crate::i18n::Strings,
) {
    ui.heading(t.cost_per_day);
    let days: Vec<(&String, &f64)> = data.cost_by_day.iter().collect();
    if days.is_empty() {
        ui.label(
            egui::RichText::new(t.no_cost_data)
                .small()
                .color(theme.text_faint),
        );
        return;
    }
    let days = &days[days.len().saturating_sub(30)..];
    let max = days.iter().map(|(_, c)| **c).fold(0.0_f64, f64::max);

    let height = 120.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let bar_w = rect.width() / days.len() as f32;
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme.panel);
    for (i, (day, cost)) in days.iter().enumerate() {
        let frac = if max > 0.0 {
            (**cost / max) as f32
        } else {
            0.0
        };
        let bar = egui::Rect::from_min_max(
            egui::pos2(rect.left() + bar_w * i as f32 + 1.0, rect.bottom() - 4.0),
            egui::pos2(
                rect.left() + bar_w * (i + 1) as f32 - 1.0,
                rect.bottom() - 4.0 - (height - 16.0) * frac,
            ),
        );
        painter.rect_filled(bar, 2.0, theme.accent);
        // Hover the bar's column for the exact numbers.
        let hover_id = egui::Id::new("dashboard_cost_day").with(i);
        let column = egui::Rect::from_min_max(
            egui::pos2(bar.left(), rect.top()),
            egui::pos2(bar.right(), rect.bottom()),
        );
        ui.interact(column, hover_id, egui::Sense::hover())
            .on_hover_text(format!("{} — {}", day, fmt_usd(**cost)));
    }
    ui.label(
        egui::RichText::new(format!(
            "{} — {}",
            days.first().map(|(d, _)| d.as_str()).unwrap_or(""),
            days.last().map(|(d, _)| d.as_str()).unwrap_or("")
        ))
        .small()
        .color(theme.text_faint),
    );
}

/// Top tools by call count, as horizontal bars.
fn tool_histogram(
    ui: &mut egui::Ui,
    theme: &Theme,
    data: &DashboardData,
    t: &'static crate::i18n::Strings,
) {
    ui.heading(t.tool_usage);
    let top: Vec<&(String, u64)> = data.tool_uses.iter().take(12).collect();
    if top.is_empty() {
        ui.label(
            egui::RichText::new(t.no_tool_calls)
                .small()
                .color(theme.text_faint),
        );
        return;
    }
    let max = top.iter().map(|(_, c)| *c).max().unwrap_or(1);
    for (name, count) in top {
        hbar(ui, theme, name, *count, max, theme.accent_dim);
    }
}

/// One project card: name, sessions, spend, tokens, last activity.
fn project_cards(
    ui: &mut egui::Ui,
    theme: &Theme,
    data: &DashboardData,
    t: &'static crate::i18n::Strings,
) {
    if data.project_rollups.is_empty() {
        ui.label(
            egui::RichText::new(t.no_projects_found)
                .small()
                .color(theme.text_faint),
        );
        return;
    }
    for p in &data.project_rollups {
        egui::Frame::new()
            .fill(theme.panel)
            .corner_radius(egui::CornerRadius::same(theme.radius as u8))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    // The project path may exceed a narrow window — it
                    // truncates into its box, full path on hover.
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(p.name.clone())
                                .strong()
                                .color(theme.text),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&p.path);
                    ui.separator();
                    ui.weak(t.n_sessions(p.sessions));
                    ui.weak(fmt_usd(p.cost_usd));
                    ui.weak(
                        t.tokens_in_out(&fmt_count(p.input_tokens), &fmt_count(p.output_tokens)),
                    );
                    if p.open_todos > 0 {
                        ui.weak(t.n_open_todos(p.open_todos));
                    }
                    if let Some(last) = &p.last_activity {
                        ui.weak(t.last_active(last));
                    }
                });
            });
        ui.add_space(4.0);
    }
}

/// A horizontal bar row: truncated label, proportional bar, value.
fn hbar(ui: &mut egui::Ui, theme: &Theme, label: &str, value: u64, max: u64, color: egui::Color32) {
    let row_h = ui.text_style_height(&egui::TextStyle::Body);
    ui.horizontal(|ui| {
        let label_w = (ui.available_width() * 0.3).clamp(20.0, 140.0);
        ui.add_sized(
            [label_w, row_h],
            egui::Label::new(egui::RichText::new(label).color(theme.text)).truncate(),
        )
        .on_hover_text(label);
        let bar_max = (ui.available_width() - 60.0).max(20.0);
        let w = if max > 0 {
            bar_max * value as f32 / max as f32
        } else {
            0.0
        };
        let (brect, resp) =
            ui.allocate_exact_size(egui::vec2(bar_max, row_h), egui::Sense::hover());
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                brect.left_top() + egui::vec2(0.0, (row_h - row_h * 0.5) / 2.0),
                egui::vec2(w, row_h * 0.5),
            ),
            2.0,
            color,
        );
        resp.on_hover_text(format!("{label}: {value}"));
        ui.label(
            egui::RichText::new(fmt_count(value))
                .small()
                .color(theme.text_dim),
        );
    });
}

/// `$1.23` / `$0.0142` (more precision for tiny amounts).
fn fmt_usd(v: f64) -> String {
    if v >= 1.0 {
        format!("${v:.2}")
    } else if v >= 0.01 {
        format!("${v:.3}")
    } else {
        format!("${v:.4}")
    }
}

/// 1234 → `1.2k`, 1234567 → `1.2M`.
fn fmt_count(v: u64) -> String {
    if v >= 1_000_000 {
        format!("{:.1}M", v as f64 / 1_000_000.0)
    } else if v >= 1_000 {
        format!("{:.1}k", v as f64 / 1_000.0)
    } else {
        v.to_string()
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use aig_core::{ProjectInfo, SessionIndex, SessionStats, SessionSummary};
    use std::collections::BTreeMap;

    fn session(id: &str, stats: SessionStats, last: Option<&str>) -> SessionSummary {
        SessionSummary {
            session_id: id.into(),
            last_timestamp: last.map(String::from),
            stats,
            ..Default::default()
        }
    }

    fn project(path: &str, sessions: Vec<SessionSummary>) -> ProjectInfo {
        ProjectInfo {
            path: path.into(),
            dir_name: format!("dir-{path}"),
            sessions,
        }
    }

    fn stats(cost: f64, by_day: &[(&str, f64)], tools: &[(&str, u64)]) -> SessionStats {
        stats_todos(cost, by_day, tools, 0)
    }

    fn stats_todos(
        cost: f64,
        by_day: &[(&str, f64)],
        tools: &[(&str, u64)],
        open_todos: u64,
    ) -> SessionStats {
        SessionStats {
            cost_usd: cost,
            cost_by_day: by_day
                .iter()
                .map(|(d, c)| ((*d).to_string(), *c))
                .collect::<BTreeMap<_, _>>(),
            tool_uses: tools.iter().map(|(t, n)| ((*t).to_string(), *n)).collect(),
            open_todos,
            ..Default::default()
        }
    }

    fn index() -> SessionIndex {
        SessionIndex {
            projects: vec![
                project(
                    "/home/u/alpha",
                    vec![
                        session(
                            "s1",
                            stats_todos(
                                1.0,
                                &[("2026-12-08", 1.0)],
                                &[("Read", 3), ("Bash", 1)],
                                2,
                            ),
                            Some("2026-12-08T10:00:00.000Z"),
                        ),
                        session(
                            "s2",
                            stats_todos(0.5, &[("2026-12-07", 0.5)], &[("Bash", 2)], 1),
                            Some("2026-12-07T09:00:00.000Z"),
                        ),
                    ],
                ),
                project(
                    "/home/u/beta",
                    vec![session(
                        "s3",
                        stats(2.0, &[("2026-12-08", 2.0)], &[("Read", 1)]),
                        Some("2026-12-08T12:00:00.000Z"),
                    )],
                ),
            ],
        }
    }

    #[test]
    fn aggregate_sums_costs_tokens_days_and_tools() {
        let d = aggregate(&index());
        assert_eq!(d.sessions, 3);
        assert_eq!(d.projects, 2);
        assert!((d.cost_usd - 3.5).abs() < 1e-9);
        assert_eq!(d.cost_by_day.get("2026-12-07"), Some(&0.5));
        assert_eq!(d.cost_by_day.get("2026-12-08"), Some(&3.0));
        // Tool totals sorted descending.
        assert_eq!(d.tool_uses, vec![("Read".into(), 4), ("Bash".into(), 3)]);
    }

    #[test]
    fn project_rollups_sort_by_cost_and_pick_last_activity() {
        let d = aggregate(&index());
        assert_eq!(d.project_rollups.len(), 2);
        let beta = &d.project_rollups[0];
        assert_eq!(beta.name, "beta");
        assert!((beta.cost_usd - 2.0).abs() < 1e-9);
        assert_eq!(beta.sessions, 1);
        assert_eq!(
            beta.last_activity.as_deref(),
            Some("2026-12-08T12:00:00.000Z")
        );
        let alpha = &d.project_rollups[1];
        assert_eq!(alpha.name, "alpha");
        assert_eq!(alpha.sessions, 2);
        // Newest of the project's sessions, not the first.
        assert_eq!(
            alpha.last_activity.as_deref(),
            Some("2026-12-08T10:00:00.000Z")
        );
    }

    /// Open todos sum across a project's sessions (item 29's deferred
    /// count); projects with none keep 0 so cards stay uncluttered.
    #[test]
    fn project_rollups_sum_open_todos() {
        let d = aggregate(&index());
        let alpha = &d.project_rollups[1];
        assert_eq!(alpha.open_todos, 3, "sums across s1 (2) and s2 (1)");
        let beta = &d.project_rollups[0];
        assert_eq!(beta.open_todos, 0, "no TodoWrite usage = zero");
    }

    #[test]
    fn renders_within_narrow_windows() {
        let ctx = egui::Context::default();
        let theme = aig_render::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let index = index();
        for width in [900.0, 300.0, 200.0] {
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 600.0));
            let mut overflow = 0.0;
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let avail = ui.max_rect();
                            show(ui, &theme, &index, &crate::i18n::EN);
                            overflow = ui.min_rect().right() - avail.right();
                        });
                    },
                );
            }
            assert!(
                overflow < 1.0,
                "dashboard overflows a {width}px window by {overflow:.1}px"
            );
        }
    }

    #[test]
    fn formats_numbers() {
        assert_eq!(fmt_usd(12.3456), "$12.35");
        assert_eq!(fmt_usd(0.0142), "$0.014");
        assert_eq!(fmt_usd(0.00042), "$0.0004");
        assert_eq!(fmt_count(999), "999");
        assert_eq!(fmt_count(1234), "1.2k");
        assert_eq!(fmt_count(1_234_567), "1.2M");
    }
}
