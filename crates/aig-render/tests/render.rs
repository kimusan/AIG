//! Headless rendering smoke tests: exercise the markdown and code widgets
//! through a real egui::Context without a window. Catches panics in layout
//! code that plain unit tests miss.

use aig_render::code::code_block;
use aig_render::markdown::markdown;
use aig_render::ThemePreference;
use egui::RawInput;

const SAMPLE_MD: &str = r#"# Heading

Some **bold**, *italic*, `inline code` and a [link](https://example.com).

- item one
- item two

> quoted text

| a | b |
|---|---|
| 1 | 2 |

```rust
fn main() {
    println!("hello");
}
```
"#;

fn render_with(theme_dark: bool) {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let theme = if theme_dark {
        ThemePreference::Dark.theme()
    } else {
        ThemePreference::Light.theme()
    };
    theme.apply(&ctx);

    for _ in 0..3 {
        let _ = ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                markdown(ui, &theme, SAMPLE_MD);
                code_block(
                    ui,
                    &theme,
                    "let x: u32 = 1;\nprintln!(\"{x}\");\n",
                    "rust",
                    true,
                );
                code_block(ui, &theme, "{\"key\": [1, 2]}", "json", false);
                code_block(ui, &theme, "no language hint", "", false);
                // Adversarial inputs.
                markdown(ui, &theme, "");
                markdown(ui, &theme, "\n\n\n");
                markdown(ui, &theme, "```");
                markdown(ui, &theme, "| broken | table\n| no | body |");
                code_block(ui, &theme, &"x".repeat(10_000), "rust", false);
                // Virtualized path (§9): >2k lines render without
                // panicking, with and without the number gutter.
                let huge: String = (0..2_500)
                    .map(|i| format!("fn line_{i}() {{ /* body */ }}\n"))
                    .collect();
                code_block(ui, &theme, &huge, "rust", true);
                code_block(ui, &theme, &huge, "rust", false);
            });
        });
    }
}

#[test]
fn markdown_and_code_render_dark() {
    render_with(true);
}

#[test]
fn markdown_and_code_render_light() {
    render_with(false);
}

#[test]
fn all_builtin_themes_apply() {
    let ctx = egui::Context::default();
    for pref in aig_render::BUILTIN_THEMES {
        pref.theme().apply(&ctx);
    }
}

#[test]
fn diff_view_renders_both_themes() {
    for dark in [true, false] {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = if dark {
            ThemePreference::Dark.theme()
        } else {
            ThemePreference::Light.theme()
        };
        theme.apply(&ctx);
        let _ = ctx.run(RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                aig_render::diff::diff_view(
                    ui,
                    &theme,
                    "fn main() {\n    old();\n}",
                    "fn main() {\n    new();\n    extra();\n}",
                );
                // Adversarial: empty sides, no trailing newline, huge input.
                aig_render::diff::diff_view(ui, &theme, "", "all new");
                aig_render::diff::diff_view(ui, &theme, "gone", "");
                aig_render::diff::diff_view(ui, &theme, &"x\n".repeat(5000), &"y\n".repeat(5000));
            });
        });
    }
}

/// Regression: markdown tables lay out at content width (Grid cells
/// never wrap), so a wide table must sit in a horizontal scroll area —
/// without the bound it grew its parent past the available width and,
/// in the session view, painted over the terminal panel.
#[test]
fn wide_markdown_table_does_not_grow_parent() {
    let ctx = egui::Context::default();
    ctx.set_fonts(egui::FontDefinitions::default());
    let theme = ThemePreference::Dark.theme();
    theme.apply(&ctx);

    let wide_cell = "cell text ".repeat(60);
    let md = format!("| a | b |\n|---|---|\n| {wide_cell} | {wide_cell} |\n\ntrailing paragraph\n");
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 300.0));
    let _ = ctx.run(
        RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                markdown(ui, &theme, &md);
                assert!(
                    ui.min_rect().right() <= 400.5,
                    "wide table must not grow the parent layout: {:?}",
                    ui.min_rect()
                );
            });
        },
    );
}
