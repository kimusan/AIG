//! Theme system: color tokens, builtin presets, light/dark switching.

use egui::{Color32, Vec2};

/// Full color/spacing token set for the app. All UI colors come from here —
/// no hardcoded colors in widgets.
#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub dark: bool,

    // panels
    pub bg: Color32,
    pub panel: Color32,
    pub sidebar: Color32,
    pub border: Color32,

    // text
    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,

    // accents
    pub accent: Color32,
    pub accent_dim: Color32,

    // chat roles
    pub user_bubble: Color32,
    pub assistant_bubble: Color32,
    pub tool_card: Color32,
    pub tool_error: Color32,
    pub thinking: Color32,

    // code
    pub code_bg: Color32,
    pub code_text: Color32,

    // status
    pub success: Color32,
    pub warning: Color32,
    pub live: Color32,

    pub spacing: Vec2,
    pub radius: f32,
}

impl Theme {
    /// Apply as the egui visuals (fonts stay managed by the app).
    ///
    /// Written into both the dark and light style slots so the OS system
    /// theme can never flip egui back to its builtin visuals.
    pub fn apply(&self, ctx: &egui::Context) {
        // Start from the builtin matching the theme's mode: dark_mode also
        // controls text color blending, so light themes must not build on
        // Visuals::dark().
        let mut v = if self.dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        v.panel_fill = self.bg;
        v.window_fill = self.panel;
        v.window_stroke = egui::Stroke::new(1.0_f32, self.border);
        v.extreme_bg_color = self.code_bg;
        v.faint_bg_color = self.sidebar;
        v.hyperlink_color = self.accent;
        v.code_bg_color = self.code_bg;

        // Widget visuals: egui paints buttons, tabs, selectable labels and
        // collapsing headers with weak_bg_fill (not bg_fill), so every
        // state needs both slots plus a themed frame stroke.
        v.widgets.noninteractive.weak_bg_fill = egui::Color32::TRANSPARENT;
        v.widgets.noninteractive.bg_fill = self.panel;
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, self.border);
        v.widgets.noninteractive.fg_stroke.color = self.text_dim;

        v.widgets.inactive.weak_bg_fill = self.tool_card;
        v.widgets.inactive.bg_fill = self.tool_card;
        v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, self.border);
        v.widgets.inactive.fg_stroke.color = self.text;

        v.widgets.hovered.weak_bg_fill = self.accent_dim;
        v.widgets.hovered.bg_fill = self.accent_dim;
        v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, self.accent);
        v.widgets.hovered.fg_stroke.color = self.text;

        v.widgets.active.weak_bg_fill = self.accent_dim;
        v.widgets.active.bg_fill = self.accent;
        v.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, self.accent);
        v.widgets.active.fg_stroke.color = self.text;

        // Open state: collapsing headers that are expanded.
        v.widgets.open.weak_bg_fill = self.tool_card;
        v.widgets.open.bg_fill = self.panel;
        v.widgets.open.bg_stroke = egui::Stroke::new(1.0_f32, self.border);
        v.widgets.open.fg_stroke.color = self.text;

        v.selection.bg_fill = self.accent_dim;
        v.selection.stroke.color = self.text;
        v.override_text_color = Some(self.text);

        // Hover/active highlights paint on the rect EXPANDED by
        // WidgetVisuals::expansion (egui default 1px), on the
        // assumption that containers carry clip headroom — but that
        // headroom (clip_rect_margin) only exists inside ScrollAreas;
        // plain panels clip exactly to their rect. AIG pins chrome
        // flush to Frame::NONE panel edges (the composer input and
        // its buttons, the ☰ toolbar), so the expanded highlight was
        // cut at every flush edge: hovering the composer input, the
        // send button or the ☰ menu showed their accent borders
        // missing on the flush sides (Windows field report: "borders
        // clipped on hover"). Zero expansion paints the highlight
        // exactly on the widget — nothing outside, nothing to clip,
        // in every container.
        v.widgets.hovered.expansion = 0.0;
        v.widgets.active.expansion = 0.0;

        // Both slots: ctx.set_visuals only overrides the currently active
        // one, and a system-theme event would resurrect the other builtin.
        ctx.set_visuals_of(egui::Theme::Dark, v.clone());
        ctx.set_visuals_of(egui::Theme::Light, v);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreference {
    #[default]
    Dark,
    Light,
    SolarizedDark,
    SolarizedLight,
    GruvboxDark,
    TokyoNight,
    Nord,
    HighContrast,
}

pub const BUILTIN_THEMES: &[ThemePreference] = &[
    ThemePreference::Dark,
    ThemePreference::Light,
    ThemePreference::SolarizedDark,
    ThemePreference::SolarizedLight,
    ThemePreference::GruvboxDark,
    ThemePreference::TokyoNight,
    ThemePreference::Nord,
    ThemePreference::HighContrast,
];

impl ThemePreference {
    pub fn label(&self) -> &'static str {
        match self {
            ThemePreference::Dark => "Midnight (dark)",
            ThemePreference::Light => "Daylight (light)",
            ThemePreference::SolarizedDark => "Solarized Dark",
            ThemePreference::SolarizedLight => "Solarized Light",
            ThemePreference::GruvboxDark => "Gruvbox Dark",
            ThemePreference::TokyoNight => "Tokyo Night",
            ThemePreference::Nord => "Nord",
            ThemePreference::HighContrast => "High Contrast",
        }
    }

    /// Stable machine identifier for the config file. Never rename an
    /// existing key; only add new ones.
    pub fn key(&self) -> &'static str {
        match self {
            ThemePreference::Dark => "midnight-dark",
            ThemePreference::Light => "daylight-light",
            ThemePreference::SolarizedDark => "solarized-dark",
            ThemePreference::SolarizedLight => "solarized-light",
            ThemePreference::GruvboxDark => "gruvbox-dark",
            ThemePreference::TokyoNight => "tokyo-night",
            ThemePreference::Nord => "nord",
            ThemePreference::HighContrast => "high-contrast",
        }
    }

    /// Inverse of [`Self::key`]; unknown keys fall back to Dark.
    pub fn from_key(key: &str) -> Self {
        BUILTIN_THEMES
            .iter()
            .find(|t| t.key() == key)
            .copied()
            .unwrap_or_default()
    }

    pub fn theme(&self) -> Theme {
        match self {
            ThemePreference::Dark => Theme {
                name: "Midnight".into(),
                dark: true,
                bg: c(0x181818),
                panel: c(0x202020),
                sidebar: c(0x1d1d1d),
                border: c(0x333333),
                text: c(0xe8e8e8),
                text_dim: c(0x9a9a9a),
                text_faint: c(0x666666),
                accent: c(0xd97706),
                accent_dim: c(0x3a2c14),
                user_bubble: c(0x2a2118),
                assistant_bubble: c(0x202020),
                tool_card: c(0x232323),
                tool_error: c(0x3a1a1a),
                thinking: c(0x1c2230),
                code_bg: c(0x141414),
                code_text: c(0xdcdcdc),
                success: c(0x4ade80),
                warning: c(0xfbbf24),
                live: c(0x22d3ee),
                spacing: Vec2::new(8.0, 6.0),
                radius: 6.0,
            },
            ThemePreference::Light => Theme {
                name: "Daylight".into(),
                dark: false,
                bg: c(0xffffff),
                panel: c(0xf5f5f4),
                sidebar: c(0xf0f0ee),
                border: c(0xd4d4d4),
                text: c(0x1c1c1c),
                text_dim: c(0x555555),
                text_faint: c(0x999999),
                accent: c(0xb45309),
                accent_dim: c(0xf3e3cf),
                user_bubble: c(0xfdf0dd),
                assistant_bubble: c(0xffffff),
                tool_card: c(0xf3f3f1),
                tool_error: c(0xfde3e3),
                thinking: c(0xe9eef8),
                code_bg: c(0xf4f4f2),
                code_text: c(0x24292e),
                success: c(0x15803d),
                warning: c(0xb45309),
                live: c(0x0e7490),
                spacing: Vec2::new(8.0, 6.0),
                radius: 6.0,
            },
            ThemePreference::SolarizedDark => Theme {
                name: "Solarized Dark".into(),
                dark: true,
                bg: c(0x002b36),
                panel: c(0x073642),
                sidebar: c(0x03303d),
                border: c(0x0a4553),
                text: c(0x93a1a1),
                text_dim: c(0x657b83),
                text_faint: c(0x586e75),
                accent: c(0x268bd2),
                accent_dim: c(0x0a4a63),
                user_bubble: c(0x07404a),
                assistant_bubble: c(0x002b36),
                tool_card: c(0x063845),
                tool_error: c(0x4a2522),
                thinking: c(0x0b3a4a),
                code_bg: c(0x00252e),
                code_text: c(0x839496),
                success: c(0x859900),
                warning: c(0xb58900),
                live: c(0x2aa198),
                spacing: Vec2::new(8.0, 6.0),
                radius: 4.0,
            },
            ThemePreference::SolarizedLight => Theme {
                name: "Solarized Light".into(),
                dark: false,
                bg: c(0xfdf6e3),
                panel: c(0xeee8d5),
                sidebar: c(0xf2ecda),
                border: c(0xdcd6c1),
                text: c(0x586e75),
                text_dim: c(0x839496),
                text_faint: c(0x93a1a1),
                accent: c(0x268bd2),
                accent_dim: c(0xd3e8f5),
                user_bubble: c(0xf5eedb),
                assistant_bubble: c(0xfdf6e3),
                tool_card: c(0xf0e9d6),
                tool_error: c(0xf7dede),
                thinking: c(0xe9f0f6),
                code_bg: c(0xf5efdc),
                code_text: c(0x657b83),
                success: c(0x859900),
                warning: c(0xb58900),
                live: c(0x2aa198),
                spacing: Vec2::new(8.0, 6.0),
                radius: 4.0,
            },
            ThemePreference::GruvboxDark => Theme {
                name: "Gruvbox Dark".into(),
                dark: true,
                bg: c(0x282828),
                panel: c(0x32302f),
                sidebar: c(0x2c2a29),
                border: c(0x3c3836),
                text: c(0xebdbb2),
                text_dim: c(0xbdae93),
                text_faint: c(0x928374),
                accent: c(0xfe8019),
                accent_dim: c(0x4a3521),
                user_bubble: c(0x3a3227),
                assistant_bubble: c(0x282828),
                tool_card: c(0x2f2d2b),
                tool_error: c(0x4c3432),
                thinking: c(0x2b2f3a),
                code_bg: c(0x1d2021),
                code_text: c(0xd5c4a1),
                success: c(0xb8bb26),
                warning: c(0xfabd2f),
                live: c(0x83a598),
                spacing: Vec2::new(8.0, 6.0),
                radius: 4.0,
            },
            ThemePreference::TokyoNight => Theme {
                name: "Tokyo Night".into(),
                dark: true,
                bg: c(0x1a1b26),
                panel: c(0x24283b),
                sidebar: c(0x1f2335),
                border: c(0x2f334d),
                text: c(0xc0caf5),
                text_dim: c(0x8189af),
                text_faint: c(0x565f89),
                accent: c(0x7aa2f7),
                accent_dim: c(0x2a3355),
                user_bubble: c(0x272b40),
                assistant_bubble: c(0x1a1b26),
                tool_card: c(0x22263a),
                tool_error: c(0x3b2733),
                thinking: c(0x202640),
                code_bg: c(0x16161e),
                code_text: c(0xa9b1d6),
                success: c(0x9ece6a),
                warning: c(0xe0af68),
                live: c(0x7dcfff),
                spacing: Vec2::new(8.0, 6.0),
                radius: 6.0,
            },
            ThemePreference::Nord => Theme {
                name: "Nord".into(),
                dark: true,
                bg: c(0x2e3440),
                panel: c(0x3b4252),
                sidebar: c(0x343b4a),
                border: c(0x4c566a),
                text: c(0xeceff4),
                text_dim: c(0xb9c2d0),
                text_faint: c(0x7b88a1),
                accent: c(0x88c0d0),
                accent_dim: c(0x3c4f5e),
                user_bubble: c(0x3d4453),
                assistant_bubble: c(0x2e3440),
                tool_card: c(0x37404f),
                tool_error: c(0x4f3b44),
                thinking: c(0x35404e),
                code_bg: c(0x272c36),
                code_text: c(0xd8dee9),
                success: c(0xa3be8c),
                warning: c(0xebcb8b),
                live: c(0x8fbcbb),
                spacing: Vec2::new(8.0, 6.0),
                radius: 6.0,
            },
            ThemePreference::HighContrast => Theme {
                name: "High Contrast".into(),
                dark: true,
                bg: c(0x000000),
                panel: c(0x0a0a0a),
                sidebar: c(0x050505),
                border: c(0x555555),
                text: c(0xffffff),
                text_dim: c(0xcccccc),
                text_faint: c(0x888888),
                accent: c(0xffcc00),
                accent_dim: c(0x333018),
                user_bubble: c(0x141414),
                assistant_bubble: c(0x000000),
                tool_card: c(0x0d0d0d),
                tool_error: c(0x3a0a0a),
                thinking: c(0x0a0a14),
                code_bg: c(0x050505),
                code_text: c(0xf0f0f0),
                success: c(0x00ff88),
                warning: c(0xffcc00),
                live: c(0x00ddff),
                spacing: Vec2::new(8.0, 6.0),
                radius: 0.0,
            },
        }
    }
}

fn c(rgb: u32) -> Color32 {
    Color32::from_rgb(
        ((rgb >> 16) & 0xff) as u8,
        ((rgb >> 8) & 0xff) as u8,
        (rgb & 0xff) as u8,
    )
}

// ---------------------------------------------------------------------------
// Custom themes (§9): flat TOML files in `<config dir>/themes/*.toml`
// ---------------------------------------------------------------------------

/// Serialize the theme as a flat TOML file. Colors are `#rrggbb`; the
/// format is deliberately a plain `key = value` table so it can be
/// hand-edited (and hand-parsed — see [`Theme::from_toml`]) without a
/// TOML dependency in the binary.
impl Theme {
    pub fn to_toml(&self) -> String {
        let mut s = String::from(
            "# AIG custom theme. Colors are \"#rrggbb\"; set dark = false\n\
             # for light themes. Unknown keys are ignored, missing keys\n\
             # fall back to the Midnight defaults.\n",
        );
        let color =
            |k: &str, v: &Color32| format!("{k} = \"#{:02x}{:02x}{:02x}\"\n", v.r(), v.g(), v.b());
        s.push_str(&format!("name = {:?}\n", self.name));
        s.push_str(&format!("dark = {}\n", self.dark));
        for (k, v) in [
            ("bg", self.bg),
            ("panel", self.panel),
            ("sidebar", self.sidebar),
            ("border", self.border),
            ("text", self.text),
            ("text_dim", self.text_dim),
            ("text_faint", self.text_faint),
            ("accent", self.accent),
            ("accent_dim", self.accent_dim),
            ("user_bubble", self.user_bubble),
            ("assistant_bubble", self.assistant_bubble),
            ("tool_card", self.tool_card),
            ("tool_error", self.tool_error),
            ("thinking", self.thinking),
            ("code_bg", self.code_bg),
            ("code_text", self.code_text),
            ("success", self.success),
            ("warning", self.warning),
            ("live", self.live),
        ] {
            s.push_str(&color(k, &v));
        }
        s.push_str(&format!("spacing_x = {}\n", self.spacing.x));
        s.push_str(&format!("spacing_y = {}\n", self.spacing.y));
        s.push_str(&format!("radius = {}\n", self.radius));
        s
    }

    /// Parse a custom theme file. Minimal by design: `key = value`
    /// lines only (comments `#…` and blank lines skipped, strings may be
    /// quoted). Missing keys keep the Midnight defaults, unknown keys
    /// are ignored, so a file written by an older/newer AIG still loads.
    pub fn from_toml(text: &str, file_stem: &str) -> Theme {
        let mut th = ThemePreference::Dark.theme();
        th.name = file_stem.to_string();
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let mut value = value.trim();
            // Strip trailing comments outside quotes (values here are
            // simple: a quote pair or a bare token).
            if !value.starts_with('"') {
                if let Some(i) = value.find('#') {
                    value = value[..i].trim();
                }
            }
            let unquoted = || {
                value
                    .strip_prefix('"')
                    .and_then(|v| v.strip_suffix('"'))
                    .unwrap_or(value)
            };
            match key {
                "name" => th.name = unquoted().to_string(),
                "dark" => th.dark = value == "true",
                "spacing_x" => {
                    if let Ok(v) = value.parse::<f32>() {
                        th.spacing.x = v;
                    }
                }
                "spacing_y" => {
                    if let Ok(v) = value.parse::<f32>() {
                        th.spacing.y = v;
                    }
                }
                "radius" => {
                    if let Ok(v) = value.parse::<f32>() {
                        th.radius = v;
                    }
                }
                _ => {
                    if let Some(v) = parse_color(unquoted()) {
                        match key {
                            "bg" => th.bg = v,
                            "panel" => th.panel = v,
                            "sidebar" => th.sidebar = v,
                            "border" => th.border = v,
                            "text" => th.text = v,
                            "text_dim" => th.text_dim = v,
                            "text_faint" => th.text_faint = v,
                            "accent" => th.accent = v,
                            "accent_dim" => th.accent_dim = v,
                            "user_bubble" => th.user_bubble = v,
                            "assistant_bubble" => th.assistant_bubble = v,
                            "tool_card" => th.tool_card = v,
                            "tool_error" => th.tool_error = v,
                            "thinking" => th.thinking = v,
                            "code_bg" => th.code_bg = v,
                            "code_text" => th.code_text = v,
                            "success" => th.success = v,
                            "warning" => th.warning = v,
                            "live" => th.live = v,
                            _ => {}
                        }
                    }
                }
            }
        }
        th
    }
}

/// `#rrggbb`, `0xrrggbb` or bare `rrggbb` → Color32.
pub fn parse_color(s: &str) -> Option<Color32> {
    let hex = s
        .strip_prefix('#')
        .or_else(|| s.strip_prefix("0x"))
        .unwrap_or(s);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let v = u32::from_str_radix(hex, 16).ok()?;
    Some(Color32::from_rgb(
        ((v >> 16) & 0xff) as u8,
        ((v >> 8) & 0xff) as u8,
        (v & 0xff) as u8,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hover/active highlights must paint EXACTLY on the widget rect
    /// (expansion 0). egui's default expands the painted rect by 1px
    /// on hover, on the assumption that containers carry
    /// clip-rect headroom — but that headroom (`clip_rect_margin`)
    /// only exists inside ScrollAreas; plain panels clip exactly to
    /// their rect. AIG pins its chrome flush to `Frame::NONE` panel
    /// edges (the composer input and its buttons, the ☰ toolbar), so
    /// the expanded highlight was cut at every flush edge: hover
    /// those widgets and their accent border was missing on the
    /// flush sides (Windows field report: "borders clipped on
    /// hover"). Zero expansion keeps every edge visible in every
    /// container.
    #[test]
    fn hover_highlights_paint_within_the_widget() {
        for pref in BUILTIN_THEMES {
            let ctx = egui::Context::default();
            pref.theme().apply(&ctx);
            for slot in [egui::Theme::Dark, egui::Theme::Light] {
                let v = ctx.style_of(slot).visuals.clone();
                assert_eq!(
                    v.widgets.hovered.expansion,
                    0.0,
                    "{}: hovered highlight must not expand past the widget rect",
                    pref.theme().name,
                );
                assert_eq!(
                    v.widgets.active.expansion,
                    0.0,
                    "{}: active highlight must not expand past the widget rect",
                    pref.theme().name,
                );
            }
        }
    }

    /// Both egui style slots must carry the theme's visuals (a system-theme
    /// event must not resurrect egui's builtin dark/light style), buttons
    /// must use the themed weak_bg_fill (that's the slot egui paints
    /// buttons/tabs/collapsing headers from), and light themes must not be
    /// built on Visuals::dark().
    #[test]
    fn apply_themes_all_widget_slots_in_both_style_slots() {
        for pref in BUILTIN_THEMES {
            let ctx = egui::Context::default();
            let theme = pref.theme();
            theme.apply(&ctx);

            for slot in [egui::Theme::Dark, egui::Theme::Light] {
                let v = ctx.style_of(slot).visuals.clone();
                assert_eq!(v.dark_mode, theme.dark, "{}: dark_mode", theme.name);
                assert_eq!(v.panel_fill, theme.bg, "{}: panel_fill", theme.name);
                assert_eq!(
                    v.widgets.inactive.weak_bg_fill, theme.tool_card,
                    "{}: button background must follow the theme (weak_bg_fill)",
                    theme.name,
                );
                assert_eq!(
                    v.widgets.inactive.bg_fill, theme.tool_card,
                    "{}: checkbox background",
                    theme.name,
                );
                assert_eq!(
                    v.widgets.open.weak_bg_fill, theme.tool_card,
                    "{}: open slot",
                    theme.name
                );
                assert_eq!(
                    v.widgets.hovered.weak_bg_fill, theme.accent_dim,
                    "{}: hover",
                    theme.name
                );
                assert_eq!(
                    v.widgets.active.bg_fill, theme.accent,
                    "{}: active",
                    theme.name
                );
                assert_eq!(
                    v.widgets.noninteractive.bg_stroke.color, theme.border,
                    "{}: frames",
                    theme.name
                );
            }
        }
    }

    /// Buttons actually painted with the Light theme must be light, not the
    /// builtin dark gray — the regression behind "tabs stay dark gray".
    #[test]
    fn light_theme_paints_light_buttons() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = ThemePreference::Light.theme();
        theme.apply(&ctx);

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = ui.button("hello");
                let _ = ui.selectable_label(true, "tab");
                egui::CollapsingHeader::new("fold").show(ui, |ui| {
                    ui.label("body");
                });
            });
        });
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = ui.button("hello");
                let _ = ui.selectable_label(true, "tab");
                egui::CollapsingHeader::new("fold").show(ui, |ui| {
                    ui.label("body");
                });
            });
        });
        let prims = ctx.tessellate(output.shapes, 1.0);
        let dark_button_fill = Color32::from_gray(60); // egui dark builtin
        for cp in &prims {
            if let egui::epaint::Primitive::Mesh(m) = &cp.primitive {
                for v in &m.vertices {
                    assert_ne!(
                        v.color, dark_button_fill,
                        "builtin dark button fill painted under the Light theme"
                    );
                }
            }
        }
    }

    /// Custom themes (§9): to_toml → from_toml round-trips every field;
    /// parsing is lenient — comments, unknown keys, and partial files
    /// keep the Midnight fallbacks; color formats are flexible.
    #[test]
    fn theme_toml_round_trip() {
        let base = ThemePreference::GruvboxDark.theme();
        let toml = base.to_toml();
        let parsed = Theme::from_toml(&toml, "file-stem");
        assert_eq!(parsed, base, "full round trip");
        // `name` from the file wins over the file stem.
        assert_eq!(parsed.name, base.name);

        // Partial file: only what it sets differs from Midnight.
        let partial = Theme::from_toml(
            "# comment line\n\naccent = \"0x268bd2\"\ndark = false\nradius = 9.5\nunknown_key = \"x\"\n",
            "my-theme",
        );
        let midnight = ThemePreference::Dark.theme();
        assert_eq!(partial.name, "my-theme");
        assert!(!partial.dark);
        assert_eq!(partial.accent, parse_color("268bd2").unwrap());
        assert_eq!(partial.radius, 9.5);
        assert_eq!(partial.bg, midnight.bg, "unset keys keep defaults");

        // Unparseable values keep defaults rather than failing the file.
        let bad = Theme::from_toml("bg = \"nope\"\nradius = abc\n", "x");
        assert_eq!(bad.bg, midnight.bg);
        assert_eq!(bad.radius, midnight.radius);
    }
}
