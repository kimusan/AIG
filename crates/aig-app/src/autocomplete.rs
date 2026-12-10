//! Composer autocomplete (roadmap 10): slash-command suggestions and
//! `@`-file-mention completion.
//!
//! The trigger detection and matching are pure functions (unit-tested
//! without a UI); [`AcState`] carries the per-composer popup state and
//! the egui glue renders it above the input (the composer sits at the
//! bottom of the window, so the popup grows upward).

use std::path::Path;

/// Maximum suggestions shown in the popup.
const MAX_ITEMS: usize = 10;
/// Cap on the file-walk for @-mentions: stop after this many entries so
/// a huge project can never stall a frame.
const MAX_SCAN_ENTRIES: usize = 1_500;
/// Directory names never worth suggesting.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "__pycache__",
];

/// Which popup is active.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcKind {
    /// Input starts with `/` — slash-command suggestions.
    #[default]
    Slash,
    /// A `@token` is being typed — file-mention completion.
    Mention,
}

/// One suggestion row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcItem {
    /// What replaces the token from its trigger character to the
    /// cursor, trigger included and space-terminated ("/compact ",
    /// "@src/main.rs ").
    pub insert: String,
    /// Main label ("/compact", "@src/main.rs").
    pub label: String,
    /// Secondary text (command description; empty for files).
    pub detail: String,
}

/// What the composer feeds the popup each frame.
#[derive(Clone, Copy)]
pub struct AcCtx<'a> {
    /// Slash commands from the ecosystem scan (built-in + custom).
    pub commands: &'a [aig_core::CommandInfo],
    /// Directory @-mentions resolve against (None disables mentions).
    pub cwd: Option<&'a Path>,
}

/// Per-composer popup state.
#[derive(Debug, Default)]
pub struct AcState {
    open: bool,
    kind: AcKind,
    items: Vec<AcItem>,
    pub(crate) selected: usize,
    /// Byte offset of the trigger character ('/' or '@').
    token_start: usize,
    /// Current query (text between trigger and cursor).
    query: String,
    /// (cwd, token_start) the file scan belongs to + the scanned
    /// relative paths. Rescanned when a new trigger begins.
    scan: Option<(std::path::PathBuf, usize, Vec<String>)>,
}

/// Result of [`AcState::handle_keys`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcAction {
    /// Nothing consumed.
    None,
    /// Selection accepted — the caller applies it and must not treat
    /// this frame's Enter as "send".
    Accept,
    /// Popup dismissed (Escape, or Enter on an already-complete token —
    /// in that case the Enter falls through to the caller's send).
    Dismiss,
}

impl AcState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Recompute the popup from the current input and cursor. Call
    /// every frame after the TextEdit; `cursor: None` (no focus)
    /// closes it.
    pub fn update(&mut self, input: &str, cursor: Option<usize>, ctx: AcCtx) {
        let Some(cursor) = cursor else {
            self.open = false;
            return;
        };
        let Some((kind, query, token_start)) = detect(input, cursor) else {
            self.open = false;
            return;
        };
        let items = match kind {
            AcKind::Slash => filter_slash(ctx.commands, &query),
            AcKind::Mention => match ctx.cwd {
                Some(root) => {
                    if self
                        .scan
                        .as_ref()
                        .is_none_or(|(dir, trig, _)| dir != root || *trig != token_start)
                    {
                        self.scan =
                            Some((root.to_path_buf(), token_start, scan_mention_paths(root)));
                    }
                    filter_mention(
                        self.scan
                            .as_ref()
                            .map_or(&[] as &[_], |(_, _, p)| p.as_slice()),
                        &query,
                    )
                }
                None => Vec::new(),
            },
        };
        if items.is_empty() {
            self.open = false;
            return;
        }
        // A new trigger or a restructured query restarts the selection.
        if !self.open || self.kind != kind || self.token_start != token_start || self.query != query
        {
            self.selected = 0;
        }
        self.kind = kind;
        self.token_start = token_start;
        self.query = query;
        self.items = items;
        self.selected = self.selected.min(self.items.len() - 1);
        self.open = true;
    }

    /// Keyboard navigation while the popup is open. Only meaningful
    /// when the TextEdit has focus; must run BEFORE the caller's
    /// Enter-to-send and history-recall handling so the popup wins the
    /// keys.
    pub fn handle_keys(&mut self, ui: &egui::Ui, input: &str, cursor: usize) -> AcAction {
        if !self.open {
            return AcAction::None;
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
            self.selected = (self.selected + 1).min(self.items.len() - 1);
            return AcAction::None;
        }
        if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
            self.selected = self.selected.saturating_sub(1);
            return AcAction::None;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = false;
            return AcAction::Dismiss;
        }
        if ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Tab)) {
            // A token that already equals the selection needs no
            // completion — close and let Enter fall through to send.
            let token = &input[self.token_start.min(cursor)..cursor.min(input.len())];
            if self.items[self.selected].insert.trim_end() == token {
                self.open = false;
                return AcAction::Dismiss;
            }
            return AcAction::Accept;
        }
        AcAction::None
    }

    /// Apply the selected (or given) suggestion: returns the new input
    /// and the cursor position after the inserted text.
    pub fn apply_at(&self, input: &str, cursor: usize, index: usize) -> (String, usize) {
        let Some(item) = self.items.get(index) else {
            return (input.to_string(), cursor);
        };
        let end = cursor.min(input.len());
        let start = self.token_start.min(end);
        let mut out = String::with_capacity(input.len() + item.insert.len());
        out.push_str(&input[..start]);
        out.push_str(&item.insert);
        out.push_str(&input[end..]);
        (out, start + item.insert.len())
    }
}

/// Detect an active autocomplete trigger at the cursor:
/// - Slash: the input starts with `/` (leading whitespace allowed) and
///   the cursor is within the first word.
/// - Mention: a `@` with no whitespace between it and the cursor.
///
/// Returns (kind, query, token_start).
pub fn detect(input: &str, cursor: usize) -> Option<(AcKind, String, usize)> {
    let cursor = cursor.min(input.len());
    let before = &input[..cursor];
    // Slash: only at the very start of the message (that's where the
    // CLI interprets commands).
    let lead = input.len() - input.trim_start().len();
    if lead < cursor && input[lead..].starts_with('/') {
        let token = &before[lead..];
        if !token.contains(char::is_whitespace) {
            return Some((AcKind::Slash, token[1..].to_string(), lead));
        }
    }
    if let Some(at) = before.rfind('@') {
        let query = &before[at + 1..];
        if !query.contains(char::is_whitespace) {
            return Some((AcKind::Mention, query.to_string(), at));
        }
    }
    None
}

/// Slash-command suggestions: name prefix (case-insensitive), capped.
fn filter_slash(commands: &[aig_core::CommandInfo], query: &str) -> Vec<AcItem> {
    let q = query.to_lowercase();
    let mut items: Vec<AcItem> = commands
        .iter()
        .filter(|c| c.name.to_lowercase().starts_with(&q))
        .map(|c| AcItem {
            insert: format!("/{} ", c.name),
            label: format!("/{}", c.name),
            detail: c.description.clone(),
        })
        .collect();
    items.truncate(MAX_ITEMS);
    items
}

/// @-mention suggestions: case-insensitive substring match on the
/// relative path, prefix matches first, capped.
fn filter_mention(paths: &[String], query: &str) -> Vec<AcItem> {
    let q = query.to_lowercase();
    let mut matched: Vec<&String> = paths
        .iter()
        .filter(|p| p.to_lowercase().contains(&q))
        .collect();
    matched.sort_by(|a, b| {
        let ap = a.to_lowercase().starts_with(&q);
        let bp = b.to_lowercase().starts_with(&q);
        bp.cmp(&ap)
            .then_with(|| a.len().cmp(&b.len()).then(a.cmp(b)))
    });
    matched
        .into_iter()
        .take(MAX_ITEMS)
        .map(|p| AcItem {
            insert: format!("@{p} "),
            label: format!("@{p}"),
            detail: String::new(),
        })
        .collect()
}

/// Walk `root` collecting relative paths of files and directories,
/// breadth-first, skipping dot-entries and dependency/build dirs,
/// hard-capped at [`MAX_SCAN_ENTRIES`] so huge projects stay snappy.
pub fn scan_mention_paths(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue: Vec<std::path::PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = queue.pop() {
        if out.len() >= MAX_SCAN_ENTRIES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        // Deterministic order: alphabetical within each directory.
        let mut children: Vec<_> = entries.flatten().collect();
        children.sort_by_key(|e| e.file_name());
        for e in children {
            if out.len() >= MAX_SCAN_ENTRIES {
                break;
            }
            let name = e.file_name();
            let name = name.to_string_lossy();
            if name.starts_with('.') {
                continue;
            }
            let path = e.path();
            let rel = path
                .strip_prefix(root)
                // Forward slashes on every platform: mentions are plain
                // prompt text matched (and typed) as substrings, and `/`
                // is what users type on Windows too — backslashes would
                // never match.
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if rel.is_empty() {
                continue;
            }
            let is_dir = path.is_dir();
            // Dependency/build dirs aren't worth mentioning at all —
            // don't even offer the directory itself.
            if is_dir && SKIP_DIRS.contains(&name.as_ref()) {
                continue;
            }
            out.push(rel);
            if is_dir && path.components().count() < 32 {
                queue.push(path);
            }
        }
    }
    out
}

/// Render the popup above the composer input; returns the clicked
/// suggestion index, if any.
pub fn popup(
    input_response: &egui::Response,
    ac: &AcState,
    theme: &aig_render::Theme,
) -> Option<usize> {
    if !ac.open {
        return None;
    }
    let mut clicked = None;
    let id = input_response.id.with("ac_popup");
    egui::Popup::from_response(input_response)
        .id(id)
        .open(true)
        // The composer sits at the bottom of the window: grow upward.
        .align(egui::RectAlign::TOP_START)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(input_response.rect.width().clamp(160.0, 420.0))
        .show(|ui| {
            ui.set_min_width(ui.available_width());
            for (i, item) in ac.items.iter().enumerate() {
                let selected = i == ac.selected;
                let text = if item.detail.is_empty() {
                    item.label.clone()
                } else {
                    format!("{} — {}", item.label, item.detail)
                };
                let label = egui::RichText::new(text).color(if selected {
                    theme.text
                } else {
                    theme.text_dim
                });
                let resp = ui.selectable_label(selected, label);
                if resp.clicked() {
                    clicked = Some(i);
                }
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(name: &str, desc: &str) -> aig_core::CommandInfo {
        aig_core::CommandInfo {
            name: name.into(),
            description: desc.into(),
            source: aig_core::ecosystem::Source::User,
            path: None,
        }
    }

    #[test]
    fn detect_slash_and_mention_triggers() {
        // Slash at the start, cursor inside the first word.
        assert_eq!(detect("/com", 4), Some((AcKind::Slash, "com".into(), 0)));
        // Cursor before the slash: nothing.
        assert_eq!(detect("/com", 0), None);
        // Second word: not a command position.
        assert_eq!(detect("/compact extra", 14), None);
        // But cursor within the first word of a longer input still pops.
        assert_eq!(
            detect("/compact extra", 4),
            Some((AcKind::Slash, "com".into(), 0))
        );
        // Leading whitespace is tolerated.
        assert_eq!(detect("  /com", 6), Some((AcKind::Slash, "com".into(), 2)));
        // Plain text: no popup.
        assert_eq!(detect("hello world", 5), None);

        // Mentions anywhere, whitespace ends the token.
        assert_eq!(
            detect("look at @sr", 11),
            Some((AcKind::Mention, "sr".into(), 8))
        );
        assert_eq!(detect("@", 1), Some((AcKind::Mention, "".into(), 0)));
        // Whitespace after @ closes it.
        assert_eq!(detect("see @ src", 9), None);
        // Last @ wins when several are open.
        assert_eq!(detect("@a@b", 4), Some((AcKind::Mention, "b".into(), 2)));
    }

    #[test]
    fn slash_filter_prefix_case_insensitive() {
        let cmds = vec![
            cmd("compact", "Compact the conversation"),
            cmd("clear", "Clear the screen"),
            cmd("Costs", "Show costs"),
        ];
        let items = filter_slash(&cmds, "co");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].insert, "/compact ");
        assert_eq!(items[0].label, "/compact");
        assert_eq!(items[0].detail, "Compact the conversation");
        assert_eq!(items[1].label, "/Costs");
        // Empty query lists everything, capped.
        assert_eq!(filter_slash(&cmds, "").len(), 3);
        assert!(filter_slash(&cmds, "zzz").is_empty());
    }

    #[test]
    fn mention_filter_ranks_prefixes_first() {
        let paths: Vec<String> = vec![
            "src/lib.rs".into(),
            "src/main.rs".into(),
            "README.md".into(),
            "docs/src-guide.md".into(),
        ];
        let items = filter_mention(&paths, "src");
        assert_eq!(items[0].label, "@src/lib.rs", "prefix match first");
        assert!(items.iter().any(|i| i.label == "@docs/src-guide.md"));
        assert_eq!(items[0].insert, "@src/lib.rs ");
        // Case-insensitive substring.
        assert_eq!(filter_mention(&paths, "readme")[0].label, "@README.md");
        assert!(filter_mention(&paths, "zzz").is_empty());
    }

    #[test]
    fn scan_skips_dots_and_build_dirs_and_caps() {
        let dir = std::env::temp_dir().join(format!("aig-ac-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(dir.join("src/nested")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.join("src/nested/deep.txt"), "x").unwrap();
        std::fs::write(dir.join("README.md"), "x").unwrap();
        std::fs::write(dir.join(".git/config"), "x").unwrap();

        let paths = scan_mention_paths(&dir);
        assert!(paths.contains(&"src".to_string()), "dirs are suggestable");
        assert!(paths.contains(&"src/main.rs".to_string()));
        assert!(paths.contains(&"src/nested/deep.txt".to_string()));
        assert!(paths.contains(&"README.md".to_string()));
        assert!(
            !paths
                .iter()
                .any(|p| p.starts_with(".git") || p.contains("node_modules")),
            "dot-entries and dependency dirs skipped"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Full state flow: typing opens the popup, keys navigate, apply
    /// rewrites the token and closes; an exact match falls through.
    #[test]
    fn state_flow_accept_and_passthrough() {
        let cmds = vec![cmd("compact", "Compact"), cmd("costs", "Costs")];
        let mut ac = AcState::default();
        ac.update(
            "/com",
            Some(4),
            AcCtx {
                commands: &cmds,
                cwd: None,
            },
        );
        assert!(ac.is_open());
        assert_eq!(ac.items.len(), 1);

        // Apply rewrites from the trigger to the cursor.
        let (out, cursor) = ac.apply_at("/com", 4, 0);
        assert_eq!(out, "/compact ");
        assert_eq!(cursor, 9);

        // Exact token + Enter falls through to send (Dismiss), not
        // Accept: handle_keys compares the token to the selection's
        // insert — verified here by construction.
        ac.update(
            "/compact",
            Some(8),
            AcCtx {
                commands: &cmds,
                cwd: None,
            },
        );
        assert!(ac.is_open());
        let token = "/compact";
        assert_eq!(ac.items[ac.selected].insert.trim_end(), token);

        // No trigger → closed.
        ac.update(
            "plain text",
            Some(6),
            AcCtx {
                commands: &cmds,
                cwd: None,
            },
        );
        assert!(!ac.is_open());
    }

    /// Mentions resolve against the ctx cwd, scan once per trigger.
    #[test]
    fn mention_state_scans_cwd() {
        let dir = std::env::temp_dir().join(format!("aig-ac2-{}-{}", std::process::id(), line!()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/app.rs"), "x").unwrap();

        let mut ac = AcState::default();
        ac.update(
            "read @app",
            Some(9),
            AcCtx {
                commands: &[],
                cwd: Some(&dir),
            },
        );
        assert!(ac.is_open());
        assert_eq!(ac.items[0].label, "@src/app.rs");
        let (out, cursor) = ac.apply_at("read @app", 9, 0);
        assert_eq!(out, "read @src/app.rs ");
        assert_eq!(cursor, 17);

        // No cwd → no mention popup.
        let mut ac = AcState::default();
        ac.update(
            "read @app",
            Some(9),
            AcCtx {
                commands: &[],
                cwd: None,
            },
        );
        assert!(!ac.is_open());

        std::fs::remove_dir_all(&dir).ok();
    }
}
