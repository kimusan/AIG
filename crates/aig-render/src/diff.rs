//! Unified line diff for `Edit`/`Write`-style tool calls.
//!
//! Simple LCS over lines with common prefix/suffix trimming first, which
//! keeps the DP table small for typical edits. Oversized inputs degrade to
//! whole-block added/removed rather than blowing up memory.

use egui::RichText;

use crate::code::fnv;
use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffKind {
    Equal,
    Added,
    Removed,
}

#[derive(Debug, Clone)]
pub struct DiffLine {
    pub kind: DiffKind,
    pub text: String,
}

/// Inputs larger than this many lines skip the LCS and diff as blocks.
const MAX_LCS_LINES: usize = 2000;

/// Compute a unified line diff of `old` -> `new`.
pub fn line_diff(old: &str, new: &str) -> Vec<DiffLine> {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();

    // Trim common prefix and suffix so the LCS only sees the changed middle.
    let mut p = 0;
    while p < a.len() && p < b.len() && a[p] == b[p] {
        p += 1;
    }
    let mut s = 0;
    while s < a.len() - p && s < b.len() - p && a[a.len() - 1 - s] == b[b.len() - 1 - s] {
        s += 1;
    }

    let mid_a = &a[p..a.len() - s];
    let mid_b = &b[p..b.len() - s];

    let mut out: Vec<DiffLine> = a[..p]
        .iter()
        .map(|t| DiffLine {
            kind: DiffKind::Equal,
            text: t.to_string(),
        })
        .collect();

    if mid_a.len() > MAX_LCS_LINES || mid_b.len() > MAX_LCS_LINES {
        out.extend(mid_a.iter().map(|t| DiffLine {
            kind: DiffKind::Removed,
            text: t.to_string(),
        }));
        out.extend(mid_b.iter().map(|t| DiffLine {
            kind: DiffKind::Added,
            text: t.to_string(),
        }));
    } else {
        out.extend(lcs_diff(mid_a, mid_b));
    }

    out.extend(a[a.len() - s..].iter().map(|t| DiffLine {
        kind: DiffKind::Equal,
        text: t.to_string(),
    }));
    out
}

/// Standard LCS backtrack producing Removed/Added runs.
fn lcs_diff(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    let n = a.len();
    let m = b.len();
    // dp[i][j] = LCS length of a[i..], b[j..]
    let mut dp = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            dp[i][j] = if a[i] == b[j] {
                dp[i + 1][j + 1] + 1
            } else {
                dp[i + 1][j].max(dp[i][j + 1])
            };
        }
    }

    let mut out = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < n && j < m {
        if a[i] == b[j] {
            out.push(DiffLine {
                kind: DiffKind::Equal,
                text: a[i].to_string(),
            });
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            out.push(DiffLine {
                kind: DiffKind::Removed,
                text: a[i].to_string(),
            });
            i += 1;
        } else {
            out.push(DiffLine {
                kind: DiffKind::Added,
                text: b[j].to_string(),
            });
            j += 1;
        }
    }
    while i < n {
        out.push(DiffLine {
            kind: DiffKind::Removed,
            text: a[i].to_string(),
        });
        i += 1;
    }
    while j < m {
        out.push(DiffLine {
            kind: DiffKind::Added,
            text: b[j].to_string(),
        });
        j += 1;
    }
    out
}

/// (added, removed) line counts.
pub fn diff_counts(old: &str, new: &str) -> (usize, usize) {
    let (mut added, mut removed) = (0usize, 0usize);
    for l in line_diff(old, new) {
        match l.kind {
            DiffKind::Added => added += 1,
            DiffKind::Removed => removed += 1,
            DiffKind::Equal => {}
        }
    }
    (added, removed)
}

/// Subtle translucent tint of a color for diff row backgrounds (works on
/// light and dark themes alike).
fn tint(c: egui::Color32) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 18)
}

/// Render a colored unified diff.
pub fn diff_view(ui: &mut egui::Ui, theme: &Theme, old: &str, new: &str) {
    let lines = line_diff(old, new);
    // Unique id_salt per diff: sibling diff views in one transcript would
    // otherwise share one persistent scroll state entry (see code_block).
    let scroll_id = format!(
        "diff-scroll-{:x}{:x}",
        fnv(old.as_bytes()),
        fnv(new.as_bytes())
    );
    egui::Frame::new()
        .fill(theme.code_bg)
        .corner_radius(egui::CornerRadius::same(theme.radius as u8))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::horizontal()
                .id_salt(scroll_id)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for l in &lines {
                        let (marker, color, bg) = match l.kind {
                            DiffKind::Equal => ("  ", theme.text_dim, egui::Color32::TRANSPARENT),
                            DiffKind::Added => ("+ ", theme.success, tint(theme.success)),
                            DiffKind::Removed => ("- ", theme.warning, tint(theme.warning)),
                        };
                        egui::Frame::new()
                            .fill(bg)
                            .inner_margin(egui::Margin::same(0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    RichText::new(format!("{marker}{}", l.text))
                                        .monospace()
                                        .color(color),
                                );
                            });
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(d: &[DiffLine]) -> Vec<DiffKind> {
        d.iter().map(|l| l.kind).collect()
    }

    #[test]
    fn identical_inputs_are_all_equal() {
        let d = line_diff("a\nb\nc", "a\nb\nc");
        assert!(d.iter().all(|l| l.kind == DiffKind::Equal));
        assert_eq!(diff_counts("a\nb", "a\nb"), (0, 0));
    }

    #[test]
    fn simple_edit() {
        let d = line_diff("one\ntwo\nthree", "one\nTWO\nthree");
        assert_eq!(
            kinds(&d),
            vec![
                DiffKind::Equal,
                DiffKind::Removed,
                DiffKind::Added,
                DiffKind::Equal
            ]
        );
        assert_eq!(diff_counts("one\ntwo\nthree", "one\nTWO\nthree"), (1, 1));
    }

    #[test]
    fn pure_insert_and_delete() {
        let d = line_diff("a\nb", "a\nx\nb");
        assert_eq!(
            kinds(&d),
            vec![DiffKind::Equal, DiffKind::Added, DiffKind::Equal]
        );

        let d = line_diff("a\nx\nb", "a\nb");
        assert_eq!(
            kinds(&d),
            vec![DiffKind::Equal, DiffKind::Removed, DiffKind::Equal]
        );
    }

    #[test]
    fn prefix_suffix_trim_keeps_lcs_small() {
        // 500 equal lines around one changed line.
        let big: String = (0..500).map(|i| format!("line{i}\n")).collect();
        let old = format!("{big}change-me\n{big}");
        let new = format!("{big}changed\n{big}");
        let (a, r) = diff_counts(&old, &new);
        assert_eq!((a, r), (1, 1));
    }

    #[test]
    fn empty_sides() {
        let d = line_diff("", "new content");
        assert_eq!(kinds(&d), vec![DiffKind::Added]);
        let d = line_diff("gone", "");
        assert_eq!(kinds(&d), vec![DiffKind::Removed]);
    }
}
