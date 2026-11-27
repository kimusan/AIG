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
                                if show_line_numbers {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(format!(
                                                "{:>width$}",
                                                i + 1,
                                                width = digits
                                            ))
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
                                    let color = egui::Color32::from_rgb(
                                        (*rgb >> 16) as u8,
                                        (*rgb >> 8) as u8,
                                        *rgb as u8,
                                    );
                                    job.append(
                                        text,
                                        0.0,
                                        TextFormat::simple(font_id.clone(), color),
                                    );
                                }
                                ui.add(egui::Label::new(job).selectable(true));
                                ui.end_row();
                            }
                        });
                });
        });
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
