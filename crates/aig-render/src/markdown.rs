//! Markdown rendering: pulldown-cmark → egui layout.
//!
//! Supports the subset that matters for chat transcripts: headings, lists,
//! code blocks (delegated to [`crate::code`]), blockquotes, tables, links,
//! emphasis/strong/code spans. Unknown/dropped constructs render as plain
//! text — nothing is ever lost silently to a panic.

use egui::{RichText, TextStyle};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::code::code_block;
use crate::theme::Theme;

/// Render markdown into the current ui.
pub fn markdown(ui: &mut egui::Ui, theme: &Theme, md: &str) {
    let mut parser = Parser::new_ext(md, Options::all());
    let events: Vec<Event> = parser.by_ref().collect();
    render_events(ui, theme, &events, &mut Vec::new(), None);
}

/// Render markdown where the final paragraph is allowed to be "open"
/// (streaming). `open_tail` text is appended verbatim as plain text.
pub fn markdown_open(ui: &mut egui::Ui, theme: &Theme, md: &str, open_tail: &str) {
    let mut parser = Parser::new_ext(md, Options::all());
    let events: Vec<Event> = parser.by_ref().collect();
    render_events(ui, theme, &events, &mut Vec::new(), None);
    if !open_tail.is_empty() {
        ui.label(RichText::new(open_tail).color(theme.text));
    }
}

#[derive(Clone, Copy, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    code: bool,
}

fn render_events(
    ui: &mut egui::Ui,
    theme: &Theme,
    events: &[Event],
    styles: &mut Vec<InlineStyle>,
    _ctx: Option<()>,
) {
    let mut i = 0;
    while i < events.len() {
        match &events[i] {
            Event::Start(tag) => {
                i += 1;
                i = render_block(ui, theme, events, i, tag, styles);
            }
            Event::End(_) => {
                i += 1;
            }
            Event::Text(t) => {
                ui.label(styled_text(
                    theme,
                    t,
                    styles.last().copied().unwrap_or_default(),
                ));
                i += 1;
            }
            Event::Code(t) => {
                ui.label(
                    RichText::new(t.as_ref())
                        .monospace()
                        .color(theme.accent)
                        .background_color(theme.code_bg),
                );
                i += 1;
            }
            Event::SoftBreak | Event::HardBreak => {
                ui.end_row();
                i += 1;
            }
            Event::Rule => {
                ui.add(egui::Separator::default());
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
}

/// Render one block-level element starting at index `i` (just after its
/// Start event) and return the index after its End event.
fn render_block(
    ui: &mut egui::Ui,
    theme: &Theme,
    events: &[Event],
    mut i: usize,
    tag: &Tag,
    styles: &mut Vec<InlineStyle>,
) -> usize {
    match tag {
        Tag::Paragraph => {
            ui.horizontal_wrapped(|ui| {
                i = collect_inline(ui, theme, events, i, TagEnd::Paragraph, styles);
            });
            ui.add_space(theme.spacing.y);
            i
        }
        Tag::Heading { level, .. } => {
            let style = match level {
                pulldown_cmark::HeadingLevel::H1 => TextStyle::Heading,
                pulldown_cmark::HeadingLevel::H2 => TextStyle::Name("h2".into()),
                _ => TextStyle::Button,
            };
            ui.horizontal_wrapped(|ui| {
                let text = collect_text(events, i, TagEnd::Heading(*level));
                let rt = rich_heading(ui, theme, style, text);
                ui.label(rt);
            });
            ui.add_space(theme.spacing.y * 0.5);
            skip_to_end(events, i, TagEnd::Heading(*level))
        }
        Tag::CodeBlock(kind) => {
            let end = find_end(events, i, TagEnd::CodeBlock);
            let code = collect_text_range(events, i, end);
            let lang = match kind {
                CodeBlockKind::Fenced(l) => l.to_string(),
                CodeBlockKind::Indented => String::new(),
            };
            code_block(ui, theme, &code, &lang, code.lines().count() > 3);
            ui.add_space(theme.spacing.y);
            end + 1
        }
        Tag::List(_) => {
            let mut n = 0usize;
            while i < events.len() {
                match &events[i] {
                    Event::Start(Tag::Item) => {
                        n += 1;
                        i += 1;
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(format!("{n}. ")).color(theme.accent).strong());
                            i = collect_inline(ui, theme, events, i, TagEnd::Item, styles);
                        });
                    }
                    Event::End(TagEnd::List(_)) => {
                        i += 1;
                        break;
                    }
                    _ => {
                        i += 1;
                    }
                }
            }
            ui.add_space(theme.spacing.y);
            i
        }
        Tag::BlockQuote(_) => {
            let end = find_end(events, i, TagEnd::BlockQuote(Default::default()));
            egui::Frame::new()
                .fill(theme.sidebar)
                .corner_radius(egui::CornerRadius::same(theme.radius as u8))
                .inner_margin(egui::Margin::same(8))
                .stroke(egui::Stroke::new(2.0_f32, theme.border))
                .show(ui, |ui| {
                    let sub: Vec<Event> = events[i..end].to_vec();
                    render_events(ui, theme, &sub, &mut vec![InlineStyle::default()], None);
                });
            ui.add_space(theme.spacing.y);
            end + 1
        }
        Tag::Table(_) => {
            let end = find_end(events, i, TagEnd::Table);
            let mut rows: Vec<Vec<String>> = Vec::new();
            let mut j = i;
            while j < end {
                match &events[j] {
                    Event::Start(Tag::TableHead) => {
                        j += 1;
                        let (row, nj) = collect_cells(events, j);
                        rows.push(row);
                        j = nj;
                    }
                    Event::Start(Tag::TableRow) => {
                        j += 1;
                        let (row, nj) = collect_cells(events, j);
                        rows.push(row);
                        j = nj;
                    }
                    _ => j += 1,
                }
            }
            let table_id = format!("md-table-{}", ui.id().value());
            egui::Grid::new(table_id)
                .striped(true)
                .num_columns(rows.first().map(|r| r.len()).unwrap_or(1))
                .show(ui, |ui| {
                    for (ri, row) in rows.iter().enumerate() {
                        for cell in row {
                            let mut text = RichText::new(cell).color(if ri == 0 {
                                theme.accent
                            } else {
                                theme.text
                            });
                            if ri == 0 {
                                text = text.strong();
                            }
                            ui.label(text);
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(theme.spacing.y);
            end + 1
        }
        _ => {
            // Unknown container: render children inline and skip past the end.
            let end = find_end_any(events, i);
            let sub: Vec<Event> = events[i..end].to_vec();
            render_events(ui, theme, &sub, styles, None);
            end + 1
        }
    }
}

/// Consume inline events until the matching end tag, rendering text into ui.
fn collect_inline(
    ui: &mut egui::Ui,
    theme: &Theme,
    events: &[Event],
    mut i: usize,
    end_tag: TagEnd,
    styles: &mut Vec<InlineStyle>,
) -> usize {
    while i < events.len() {
        match &events[i] {
            Event::End(t) if *t == end_tag => return i + 1,
            Event::Start(Tag::Emphasis) => {
                styles.push(InlineStyle {
                    italic: true,
                    ..Default::default()
                });
                i = collect_inline(ui, theme, events, i + 1, TagEnd::Emphasis, styles);
                styles.pop();
            }
            Event::Start(Tag::Strong) => {
                styles.push(InlineStyle {
                    bold: true,
                    ..Default::default()
                });
                i = collect_inline(ui, theme, events, i + 1, TagEnd::Strong, styles);
                styles.pop();
            }
            Event::Start(_) => {
                styles.push(InlineStyle::default());
                i = collect_inline(ui, theme, events, i + 1, TagEnd::Emphasis, styles);
                styles.pop();
            }
            Event::Text(t) => {
                ui.label(styled_text(
                    theme,
                    t,
                    styles.last().copied().unwrap_or_default(),
                ));
                i += 1;
            }
            Event::Code(t) => {
                ui.label(
                    RichText::new(t.as_ref())
                        .monospace()
                        .color(theme.accent)
                        .background_color(theme.code_bg),
                );
                i += 1;
            }
            Event::SoftBreak | Event::HardBreak => {
                i += 1;
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                ui.label(RichText::new(t.as_ref()).monospace().color(theme.text_dim));
                i += 1;
            }
            _ => i += 1,
        }
    }
    i
}

fn styled_text(theme: &Theme, text: &str, style: InlineStyle) -> RichText {
    let mut rt = RichText::new(text).color(theme.text);
    if style.bold {
        rt = rt.strong();
    }
    if style.italic {
        rt = rt.italics();
    }
    if style.code {
        rt = rt.monospace().color(theme.accent);
    }
    rt
}

fn rich_heading(ui: &mut egui::Ui, theme: &Theme, style: TextStyle, text: String) -> RichText {
    let _ = ui;
    let mut rt = RichText::new(text).color(theme.text).strong();
    if let TextStyle::Name(_) = style {
        rt = rt.size(
            ui.style()
                .text_styles
                .get(&TextStyle::Heading)
                .map(|f| f.size * 0.85)
                .unwrap_or(20.0),
        );
    }
    rt
}

/// Plain-text extraction of a block's children (for code blocks, headings).
fn collect_text(events: &[Event], start: usize, end_tag: TagEnd) -> String {
    let mut out = String::new();
    for ev in &events[start..] {
        match ev {
            Event::End(t) if *t == end_tag => break,
            Event::Text(t) => out.push_str(t.as_ref()),
            Event::Code(t) => out.push_str(t.as_ref()),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

fn collect_text_range(events: &[Event], start: usize, end: usize) -> String {
    let mut out = String::new();
    for ev in &events[start..end.min(events.len())] {
        match ev {
            Event::Text(t) => out.push_str(t.as_ref()),
            Event::Code(t) => out.push_str(t.as_ref()),
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            _ => {}
        }
    }
    out
}

fn find_end(events: &[Event], start: usize, end_tag: TagEnd) -> usize {
    events[start..]
        .iter()
        .position(|e| matches!(e, Event::End(t) if *t == end_tag))
        .map(|p| start + p)
        .unwrap_or(events.len())
}

fn find_end_any(events: &[Event], start: usize) -> usize {
    let mut depth = 0usize;
    for (idx, e) in events[start..].iter().enumerate() {
        match e {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                if depth == 0 {
                    return start + idx + 1;
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    events.len()
}

fn skip_to_end(events: &[Event], start: usize, end_tag: TagEnd) -> usize {
    find_end(events, start, end_tag) + 1
}

fn collect_cells(events: &[Event], mut j: usize) -> (Vec<String>, usize) {
    let mut row = Vec::new();
    while j < events.len() {
        match &events[j] {
            Event::Start(Tag::TableCell) => {
                j += 1;
                let mut cell = String::new();
                while j < events.len() {
                    match &events[j] {
                        Event::End(TagEnd::TableCell) => {
                            j += 1;
                            break;
                        }
                        Event::Text(t) => {
                            cell.push_str(t.as_ref());
                            j += 1;
                        }
                        Event::Code(t) => {
                            cell.push_str(t.as_ref());
                            j += 1;
                        }
                        _ => j += 1,
                    }
                }
                row.push(cell);
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                j += 1;
                break;
            }
            _ => j += 1,
        }
    }
    (row, j)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parser_smoke() {
        use pulldown_cmark::{Options, Parser};
        let md = "# Hi\n\nSome **bold** text.\n\n```rust\nfn main() {}\n```\n";
        let events: Vec<_> = Parser::new_ext(md, Options::all()).collect();
        assert!(events.len() > 5);
    }
}
