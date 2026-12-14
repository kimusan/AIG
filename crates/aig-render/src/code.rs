//! Syntax-highlighted code block widget (syntect, cached per content hash).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use egui::{TextFormat, TextStyle};
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme as SynTheme, ThemeSet};
use syntect::parsing::{SyntaxReference, SyntaxSet};

use crate::theme::Theme;

struct Highlighter {
    ss: SyntaxSet,
    all: ThemeSet,
}

static HIGHLIGHTER: LazyLock<Highlighter> = LazyLock::new(|| Highlighter {
    ss: SyntaxSet::load_defaults_newlines(),
    all: ThemeSet::load_defaults(),
});

/// One styled line of code: list of (text, packed-rgb) spans.
type Line = Vec<(String, u32)>;

/// (code hash, lang hash, dark) -> styled lines
type Cache = HashMap<(u64, u64, bool), Arc<Vec<Line>>>;

thread_local! {
    static CACHE: std::cell::RefCell<Cache> = std::cell::RefCell::new(HashMap::new());
}

pub(crate) fn fnv(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn resolve_syntax(lang: &str) -> &'static SyntaxReference {
    if !lang.is_empty() {
        if let Some(s) = HIGHLIGHTER.ss.find_syntax_by_token(lang) {
            return s;
        }
    }
    HIGHLIGHTER.ss.find_syntax_plain_text()
}

fn syn_theme(dark: bool) -> &'static SynTheme {
    if dark {
        &HIGHLIGHTER.all.themes["base16-ocean.dark"]
    } else {
        &HIGHLIGHTER.all.themes["InspiredGitHub"]
    }
}

/// Render a code block with syntax highlighting and optional line numbers.
///
/// Blocks of [`VIRTUALIZE_MIN_LINES`] lines or more are virtualized
/// (§9): a capped-height scroll area that only lays out the visible
/// rows each frame, so a pasted 50k-line log costs the same as a
/// screenful.
pub fn code_block(
    ui: &mut egui::Ui,
    theme: &Theme,
    code: &str,
    lang: &str,
    show_line_numbers: bool,
) {
    let key = (fnv(code.as_bytes()), fnv(lang.as_bytes()), theme.dark);
    let lines = CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.get(&key).cloned().unwrap_or_else(|| {
            let parsed = highlight(code, lang, theme.dark);
            cache.insert(key, parsed.clone());
            parsed
        })
    });

    let font_id = TextStyle::Monospace.resolve(ui.style());
    let digits = if show_line_numbers {
        lines.len().to_string().len().max(2)
    } else {
        0
    };

    if lines.len() >= VIRTUALIZE_MIN_LINES {
        render_virtualized(ui, theme, &lines, key, show_line_numbers, digits, &font_id);
        return;
    }

    let grid_id = format!("code-grid-{key:?}");
    let scroll_id = format!("code-scroll-{key:?}");

    egui::Frame::new()
        .fill(theme.code_bg)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            egui::ScrollArea::horizontal()
                .id_salt(scroll_id)
                .show(ui, |ui| {
                    egui::Grid::new(grid_id)
                        .num_columns(if show_line_numbers { 2 } else { 1 })
                        .spacing([12.0, 0.0])
                        .show(ui, |ui| {
                            for (i, line) in lines.iter().enumerate() {
                                render_line(
                                    ui,
                                    theme,
                                    line,
                                    i,
                                    digits,
                                    show_line_numbers,
                                    &font_id,
                                );
                                ui.end_row();
                            }
                        });
                });
        });
}

/// One syntax-highlighted line of monospace text, no frame, padding or
/// line numbers — for terminal-style views where the caller paints the
/// background and the surrounding chrome. Multi-line `text` keeps
/// syntect's cross-line state (strings, heredocs), so a whole command
/// can be passed in one call.
pub fn code_line(ui: &mut egui::Ui, theme: &Theme, text: &str, lang: &str) -> egui::Response {
    let key = (fnv(text.as_bytes()), fnv(lang.as_bytes()), theme.dark);
    let lines = CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        cache.get(&key).cloned().unwrap_or_else(|| {
            let parsed = highlight(text, lang, theme.dark);
            cache.insert(key, parsed.clone());
            parsed
        })
    });

    let font_id = TextStyle::Monospace.resolve(ui.style());
    let mut job = egui::text::LayoutJob::default();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            job.append(
                "\n",
                0.0,
                TextFormat::simple(font_id.clone(), theme.code_text),
            );
        }
        if line.is_empty() {
            job.append(
                "\u{200b}",
                0.0,
                TextFormat::simple(font_id.clone(), theme.code_text),
            );
        }
        for (t, rgb) in line.iter() {
            let color = egui::Color32::from_rgb((*rgb >> 16) as u8, (*rgb >> 8) as u8, *rgb as u8);
            job.append(t, 0.0, TextFormat::simple(font_id.clone(), color));
        }
    }
    ui.add(egui::Label::new(job).selectable(true))
}

/// Blocks this long switch to row virtualization (§9): below it a block
/// still expands inline, which keeps small blocks' selection and
/// copy-friendly layout unchanged.
const VIRTUALIZE_MIN_LINES: usize = 2_000;
/// Height cap for virtualized blocks, in rows.
const VIRTUALIZE_MAX_HEIGHT_ROWS: f32 = 16.0;

/// Virtualized rendering for huge blocks: `ScrollArea::show_rows` lays
/// out only the visible row range each frame. The horizontal extent is
/// precomputed from the widest line (cheap, from the cached spans) so
/// the scrollbar doesn't jump as rows scroll in and out.
fn render_virtualized(
    ui: &mut egui::Ui,
    theme: &Theme,
    lines: &[Line],
    key: (u64, u64, bool),
    show_line_numbers: bool,
    digits: usize,
    font_id: &egui::FontId,
) {
    let row_height = ui.text_style_height(&TextStyle::Monospace);
    // Monospace advance ≈ 0.6 × line height; this only sizes the
    // horizontal extent estimate (egui's font API has no immutable
    // width probe), so precision doesn't matter.
    let char_w = (row_height * 0.6).max(1.0);
    let max_chars = lines
        .iter()
        .map(|l| l.iter().map(|(t, _)| t.chars().count()).sum::<usize>())
        .max()
        .unwrap_or(0);
    // Line-number gutter + code + breathing room for the frame padding.
    let gutter = if show_line_numbers {
        digits as f32 * char_w + 12.0
    } else {
        0.0
    };
    let content_width = gutter + max_chars as f32 * char_w + 4.0;

    egui::Frame::new()
        .fill(theme.code_bg)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt(format!("code-vscroll-{key:?}"))
                .auto_shrink([false, false])
                .max_height(row_height * VIRTUALIZE_MAX_HEIGHT_ROWS)
                .show_rows(ui, row_height, lines.len(), |ui, range| {
                    ui.set_min_width(content_width);
                    for i in range {
                        render_line(ui, theme, &lines[i], i, digits, show_line_numbers, font_id);
                    }
                });
        });
}

/// One code row: optional line number + the highlighted spans. Shared
/// by the inline grid and the virtualized scroll area.
fn render_line(
    ui: &mut egui::Ui,
    theme: &Theme,
    line: &Line,
    i: usize,
    digits: usize,
    show_line_numbers: bool,
    font_id: &egui::FontId,
) {
    if show_line_numbers {
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!("{:>width$}", i + 1, width = digits))
                    .monospace()
                    .color(theme.text_faint),
            )
            .selectable(false),
        );
    }
    let mut job = egui::text::LayoutJob::default();
    if line.is_empty() {
        job.append(
            "\u{200b}",
            0.0,
            TextFormat::simple(font_id.clone(), theme.code_text),
        );
    }
    for (text, rgb) in line.iter() {
        let color = egui::Color32::from_rgb((*rgb >> 16) as u8, (*rgb >> 8) as u8, *rgb as u8);
        job.append(text, 0.0, TextFormat::simple(font_id.clone(), color));
    }
    ui.add(egui::Label::new(job).selectable(true));
}

fn highlight(code: &str, lang: &str, dark: bool) -> Arc<Vec<Line>> {
    let syntax = resolve_syntax(lang);
    let theme = syn_theme(dark);
    let mut hl = HighlightLines::new(syntax, theme);
    let mut out = Vec::new();
    for line in syntect::util::LinesWithEndings::from(code) {
        let mut spans = Vec::new();
        if let Ok(ranges) = hl.highlight_line(line, &HIGHLIGHTER.ss) {
            for (style, text) in ranges {
                let rgb = ((style.foreground.r as u32) << 16)
                    | ((style.foreground.g as u32) << 8)
                    | style.foreground.b as u32;
                spans.push((text.trim_end_matches('\n').to_string(), rgb));
            }
        }
        out.push(spans);
    }
    Arc::new(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// code_line renders highlighted monospace text with no frame
    /// padding: same span source as code_block (the cache), but the
    /// response rect hugs the text.
    #[test]
    fn code_line_renders_highlighted_text() {
        let ctx = egui::Context::default();
        ctx.set_fonts(egui::FontDefinitions::default());
        let theme = crate::theme::ThemePreference::Dark.theme();
        theme.apply(&ctx);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let resp = code_line(ui, &theme, "cargo test --all", "bash");
                assert!(resp.rect.width() > 20.0, "text laid out: {:?}", resp.rect);
                // Multi-line commands keep one response (syntect state
                // spans the lines).
                let multi = code_line(ui, &theme, "echo one\necho two", "bash");
                assert!(multi.rect.height() > resp.rect.height());
            });
        });
    }
}
