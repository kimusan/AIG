//! Markdown rendering: pulldown-cmark → egui layout.
//!
//! Supports the subset that matters for chat transcripts: headings, lists,
//! code blocks (delegated to [`crate::code`]), blockquotes, tables, links,
//! emphasis/strong/code spans. Unknown/dropped constructs render as plain
//! text — nothing is ever lost silently to a panic.

use egui::{RichText, TextStyle};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::sync::{Arc, Mutex};

use crate::code::code_block;
use crate::theme::Theme;

/// Options for transcript markdown: everything pulldown-cmark offers
/// except smart punctuation — transcript text must render verbatim
/// ("You're" stays "You're"; the typographic `’` rewrite also splits
/// text runs, which inserts label spacing inside words).
fn parser_options() -> Options {
    Options::all() & !Options::ENABLE_SMART_PUNCTUATION
}

/// Render markdown into the current ui.
pub fn markdown(ui: &mut egui::Ui, theme: &Theme, md: &str) {
    let events = cached_events(md);
    render_events(ui, theme, &events, &mut Vec::new(), None);
}

/// Render markdown where the final paragraph is allowed to be "open"
/// (streaming). `open_tail` text is appended verbatim as plain text.
pub fn markdown_open(ui: &mut egui::Ui, theme: &Theme, md: &str, open_tail: &str) {
    let events = cached_events(md);
    render_events(ui, theme, &events, &mut Vec::new(), None);
    if !open_tail.is_empty() {
        ui.label(RichText::new(open_tail).color(theme.text));
    }
}

// ---------------------------------------------------------------------------
// Parsed-event cache (§9 "cached MarkdownLayout"): messages that are
// still on screen must not be re-parsed every frame. egui's internal
// galley cache already avoids re-shaping identical text; this removes
// the remaining per-frame cost — the pulldown-cmark parse pass.
// ---------------------------------------------------------------------------

/// Cache bounds: entries beyond these are evicted, least-recently-used
/// first (a hit refreshes an entry's position).
const PARSE_CACHE_MAX_ENTRIES: usize = 512;
const PARSE_CACHE_MAX_BYTES: usize = 4 << 20;

struct ParseCacheEntry {
    hash: u64,
    bytes: usize,
    events: Arc<Vec<Event<'static>>>,
}

static PARSE_CACHE: Mutex<Vec<ParseCacheEntry>> = Mutex::new(Vec::new());

/// Parse `md` once, then serve it from the cache while it stays on
/// screen. Keyed by a 64-bit content hash — collisions are ~2⁻⁶⁴ and
/// the worst case is one message rendering wrong until eviction.
fn cached_events(md: &str) -> Arc<Vec<Event<'static>>> {
    let hash = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        md.hash(&mut h);
        h.finish()
    };
    if let Ok(mut cache) = PARSE_CACHE.lock() {
        if let Some(pos) = cache.iter().position(|e| e.hash == hash) {
            // LRU: refresh to the back.
            let entry = cache.remove(pos);
            cache.push(entry);
            return cache.last().expect("just pushed").events.clone();
        }
    }
    let events: Vec<Event<'static>> = Parser::new_ext(md, parser_options())
        .map(|e| e.into_static())
        .collect();
    let arc = Arc::new(events);
    if let Ok(mut cache) = PARSE_CACHE.lock() {
        // A racing thread may have inserted the same content; keep one.
        if cache.iter().any(|e| e.hash == hash) {
            return arc;
        }
        let bytes = md.len();
        cache.push(ParseCacheEntry {
            hash,
            bytes,
            events: arc.clone(),
        });
        let mut total: usize = cache.iter().map(|e| e.bytes).sum();
        while (total > PARSE_CACHE_MAX_BYTES || cache.len() > PARSE_CACHE_MAX_ENTRIES)
            && cache.len() > 1
        {
            let evicted = cache.remove(0);
            total -= evicted.bytes;
        }
    }
    arc
}

/// Cache size in (entries, source bytes) — tests assert reuse/eviction.
#[cfg(test)]
pub fn parse_cache_stats() -> (usize, usize) {
    let cache = PARSE_CACHE.lock().expect("parse cache");
    (cache.len(), cache.iter().map(|e| e.bytes).sum::<usize>())
}

/// Tests share the global cache; clear between cases.
#[cfg(test)]
pub fn parse_cache_clear() {
    PARSE_CACHE.lock().expect("parse cache").clear();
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
            Event::Text(_) => {
                // Adjacent Text events merge into one label: pulldown-cmark
                // splits runs (entities, …) and one label per run would put
                // widget spacing inside words ("You ' re").
                let text = collect_text_run(events, &mut i);
                ui.label(styled_text(
                    theme,
                    &text,
                    styles.last().copied().unwrap_or_default(),
                ));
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
            // A table lays out at its content width (Grid cells never
            // wrap), so a wide table must scroll, not expand its
            // parent — without this bound it grew the transcript past
            // the terminal panel's reserved area and painted over it
            // (same pattern as code blocks and diff views).
            egui::ScrollArea::horizontal()
                .id_salt(format!("md-table-scroll-{}", ui.id().value()))
                .show(ui, |ui| {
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
            Event::Text(_) => {
                // Adjacent Text events merge into one label: pulldown-cmark
                // splits runs (entities, …) and one label per run would put
                // widget spacing inside words ("You ' re").
                let text = collect_text_run(events, &mut i);
                ui.label(styled_text(
                    theme,
                    &text,
                    styles.last().copied().unwrap_or_default(),
                ));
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

/// Concatenate the Text events starting at `*i` into one string,
/// advancing `*i` past them. Style context can only change at Start/End
/// events, which stop the run — everything merged here shares one style.
fn collect_text_run(events: &[Event], i: &mut usize) -> String {
    let mut text = String::new();
    while *i < events.len() {
        match &events[*i] {
            Event::Text(t) => {
                text.push_str(t.as_ref());
                *i += 1;
            }
            _ => break,
        }
    }
    text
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
    use std::sync::Arc;

    #[test]
    fn parser_smoke() {
        use pulldown_cmark::{Options, Parser};
        let md = "# Hi\n\nSome **bold** text.\n\n```rust\nfn main() {}\n```\n";
        let events: Vec<_> = Parser::new_ext(md, Options::all()).collect();
        assert!(events.len() > 5);
    }

    /// "You're" must survive rendering verbatim: no smart-punctuation
    /// rewrite to a typographic apostrophe (which also splits the text
    /// into separate events, inserting label spacing inside the word),
    /// and entity-splits must coalesce back into one run.
    #[test]
    fn apostrophes_stay_verbatim_and_runs_coalesce() {
        use pulldown_cmark::{Event, Parser};
        let opts = super::parser_options();

        let events: Vec<_> = Parser::new_ext("You're welcome.", opts).collect();
        let texts: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.as_ref()),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            vec!["You're welcome."],
            "a plain sentence must be a single text run"
        );

        // The old failure mode: smart punctuation emits "You", "’", "re".
        let smart: Vec<_> = Parser::new_ext("You're welcome.", pulldown_cmark::Options::all())
            .filter_map(|e| match e {
                Event::Text(t) => Some(t.into_string()),
                _ => None,
            })
            .collect();
        assert!(
            smart.iter().any(|t| t.contains('\u{2019}')),
            "sanity: Options::all() really is the culprit"
        );

        // Entities split runs too; collect_text_run must merge them.
        let events: Vec<_> = Parser::new_ext("a &amp; b", opts).collect();
        let mut i = 0;
        // Skip to the first Text event.
        while i < events.len() && !matches!(events[i], Event::Text(_)) {
            i += 1;
        }
        let merged = super::collect_text_run(&events, &mut i);
        assert_eq!(merged, "a & b");
    }

    /// The parse cache (§9): identical content is parsed once and served
    /// from the cache (same Arc), different content gets its own entry,
    /// a hit refreshes LRU position so the touched entry survives while
    /// an untouched one is evicted, and the entry bound holds.
    #[test]
    fn parse_cache_reuses_and_evicts() {
        super::parse_cache_clear();

        const A: &str = "# heading\n\nparagraph one\n";
        const B: &str = "* list\n";
        let a = super::cached_events(A);
        let a2 = super::cached_events(A);
        assert!(Arc::ptr_eq(&a, &a2), "same content → same Arc");
        let b = super::cached_events(B);
        assert_eq!(super::parse_cache_stats().0, 2);

        // Refresh `a` (LRU position moves to the back), then flood with
        // unique entries up to the bound.
        let _ = super::cached_events(A);
        let filler = "x".repeat(50);
        for i in 0..super::PARSE_CACHE_MAX_ENTRIES - 2 {
            let _ = super::cached_events(&format!("{i} {filler}"));
        }
        assert_eq!(super::parse_cache_stats().0, super::PARSE_CACHE_MAX_ENTRIES);

        // One more unique entry forces exactly one eviction — the
        // least-recently-used entry, `b`. The refreshed `a` survives.
        let _ = super::cached_events("```rust\nfn x() {}\n```\n");
        let (entries, bytes) = super::parse_cache_stats();
        assert_eq!(entries, super::PARSE_CACHE_MAX_ENTRIES, "entry bound");
        assert!(bytes <= super::PARSE_CACHE_MAX_BYTES, "byte bound");
        assert!(
            Arc::ptr_eq(&a, &super::cached_events(A)),
            "refreshed entry survives LRU eviction"
        );
        assert!(
            !Arc::ptr_eq(&b, &super::cached_events(B)),
            "untouched entry was evicted (fresh parse, same content)"
        );

        super::parse_cache_clear();
    }
}
