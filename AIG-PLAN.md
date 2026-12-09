# AIG — A Native Rust GUI Frontend for claude-cli

> Design & implementation plan · Status: agreed with user · Toolkit: **egui** · Integration: **full stream-json driver**

## 1. Vision & Goals

A fast, native, cross-platform (Windows/Linux) desktop GUI that is a **frontend to the existing `claude` CLI binary** — not a reimplementation of the agent. It reuses everything the CLI already has: config, auth, models (including custom endpoints), skills, MCP servers, plugins, hooks, slash commands, and the on-disk session history. The GUI adds what a terminal can't do well: a project-grouped session browser, rich markdown/code rendering, folding, diffs, theming, and an ecosystem inspector.

**Non-goals (deliberately):** re-implementing the agent loop, talking to the Anthropic API directly (no API keys in the GUI — the CLI owns auth), or being an IDE. If `claude` isn't installed, the GUI says so and offers a link.

**Quality targets:**
- Cold start < 300ms, session list of 5,000+ sessions scrolls at 60fps
- RSS < 100MB idle (egui apps typically idle at 30–60MB), < 150MB with a large session open
- Single static binary per platform (~10–15MB), no runtime deps, no webview, no Electron-style memory tax

## 2. Key Technology Decision: GUI Toolkit

| Option | Verdict |
|---|---|
| **egui / eframe** ✅ CHOSEN | Immediate-mode, GPU-rendered, tiny binaries, trivially cross-platform (winit → Win32/X11/Wayland), best-in-class for log/scroll-heavy chat views, very low memory. Weakness: "programmer-styled" out of the box — we invest in a design system to fix that. |
| iced | Beautiful Elm-style, but retained-mode makes 10k-message virtualized chat panes harder; smaller widget ecosystem. |
| Tauri | Webview = memory overhead + Linux webkit fragility; violates "native, low memory". |
| Slint | Nice, but licensing (GPL/commercial) and younger ecosystem. |

**Decision: egui (eframe) + egui_extras, wgpu/glow backend.** Supporting crates:
- `tokio` (async process I/O), `serde`/`serde_json`, `notify` (file watching), `pulldown-cmark` (markdown), `syntect` (syntax highlighting — Sublime grammars, fast, offline), `similar` (diffs), `arboard` (clipboard/images), `native-dialog`/`rfd` (file pickers), `open` (xdg-open / ShellExecute), `directories` (platform paths).

## 3. claude-cli Data Source Map (what the GUI reads)

Everything below is read-only parsed or spawned — the CLI remains the source of truth.

| Domain | Source(s) | Notes |
|---|---|---|
| **Global config** | `~/.claude/settings.json`, `~/.claude.json` (state: projects, per-project history, `lastSessionId`, global `mcpServers`, account info) | Merge precedence: enterprise > CLI args > project local > project > user |
| **Project config** | `<project>/.claude/settings.json`, `.claude/settings.local.json`, `<project>/CLAUDE.md`, `<project>/.mcp.json` | |
| **Sessions** | `~/.claude/projects/<encoded-cwd>/*.jsonl` — one JSONL per session; each line: `sessionId, uuid, parentUuid, type (user/assistant/system/summary), message, timestamp, cwd, gitBranch, version, isSidechain, userType` | The **encoded-cwd** directory name is how sessions map to project folders; decoding it gives the grouping key. Sessions with `isSidechain` are subagent traces. `summary` lines hold short titles. |
| **Models** | `settings.json` `"model"`, `ANTHROPIC_MODEL` env, custom endpoints via `ANTHROPIC_BASE_URL` + `ANTHROPIC_AUTH_TOKEN`/`ANTHROPIC_API_KEY`, `CLAUDE_CODE_USE_BEDROCK` / `_USE_VERTEX`, `ANTHROPIC_SMALL_FAST_MODEL` | Plus the **init message** of a stream-json session reports the resolved model — the GUI displays the *effective* model, not just the config. |
| **Skills** | `~/.claude/skills/*/SKILL.md`, `<project>/.claude/skills/*/SKILL.md`, plugin-provided skills | Parse YAML frontmatter (`name`, `description`, `allowed-tools`, etc.). |
| **MCP servers** | `~/.claude.json` (`mcpServers`), `<project>/.mcp.json`, project-local settings; live status from `claude mcp list` and the stream-json init message (`mcp_servers` with connected/failed state) | |
| **Plugins** | `~/.claude/plugins/` (marketplaces + installed plugin caches, enabled/disabled registry) | Also exposes commands/skills/agents/hooks from plugins — the GUI surfaces the full tree. |
| **Slash commands** | Built-ins (reported in init message), `~/.claude/commands/*.md`, `<project>/.claude/commands/*.md`, plugin commands | |
| **Hooks** | `hooks` blocks in settings (user's example: zellij Notification/Stop hooks) | |
| **Subagents / output styles / statusline** | `~/.claude/agents/`, `.claude/agents/`, `~/.claude/output-styles/`, `statusLine` setting | |

> **Spike task (Phase 0):** formats drift between CLI versions. Phase 0 includes a "format lock" doc: run `claude --version`, dump a real session JSONL, the stream-json init/result events, and the plugins directory structure; write the parsers against those fixtures, committed as test files. Parsers must be **lenient** (unknown fields ignored, unknown line types rendered as raw collapsible JSON) so version drift degrades gracefully instead of crashing.

## 4. Architecture

```
aig/  (Cargo workspace)
├── crates/
│   ├── aig-core/        # Pure logic, no UI deps, fully unit-tested
│   │   ├── config/      # Settings merge engine, .claude.json parsing, env detection
│   │   ├── sessions/    # JSONL parser, project encoding/decoding, index, watcher
│   │   ├── ecosystem/   # Skills, MCP, plugins, hooks, commands, subagents discovery
│   │   ├── models/      # Model resolution & catalog (incl. custom/Bedrock/Vertex)
│   │   └── search/      # Full-text search (tantivy index, built lazily)
│   ├── aig-ipc/         # The claude process driver
│   │   ├── driver.rs    # spawn/resume/kill, stream-json protocol state machine
│   │   ├── events.rs    # Normalized AppEvent enum (see §5)
│   │   └── attach.rs    # Passive tailing of externally-started sessions
│   ├── aig-render/      # egui widgets: MarkdownView, CodeBlock, DiffView, ...
│   │   ├── markdown.rs  # pulldown-cmark → egui layout with incremental cache
│   │   ├── code.rs      # syntect highlighting, folding, copy button, line numbers
│   │   ├── diff.rs      # side-by-side & unified, syntax-colored
│   │   └── theme/       # Theme struct, .toml theme files, live hot-reload
│   └── aig-app/         # eframe app: layout, panels, state, keybindings
├── themes/              # Builtin themes (dark, light, solarized, gruvbox, tokyo-night, ...)
├── fixtures/            # Golden JSONL/event files for tests
└── packaging/           # MSIX/WiX for Windows; .deb, .rpm, AppImage, flatpak for Linux
```

**Process & threading model:**
- Main thread: egui render loop. **Zero parsing on the render thread for big work** — everything heavy happens off-thread.
- One shared `tokio` runtime: manages `claude` child processes (stdin/stdout/stderr pipes), file watchers (`notify`: inotify on Linux, ReadDirectoryChangesW on Windows), and the tantivy index.
- Communication: `AppEvent` via an mpsc channel; UI requests repaint (`ctx.request_repaint_after`) when events arrive — idle CPU ~0%.
- Large sessions (thousands of messages) are **lazily parsed**: the session index scans only line boundaries + `type`/`timestamp`/`summary` fields up front; full JSON parse of a message happens when it scrolls into view, with an LRU cache.

**The IPC driver (the heart of live chat):**

```
claude --output-format stream-json --input-format stream-json
       --verbose --resume <session-id>        # or fresh session
       [--include-partial-messages]           # token-level streaming (Phase 4)
       [--permission-mode <mode>] [--model <id>] ...
```

- The GUI writes user turns as `{"type":"user","message":{...}}` JSONL lines to stdin.
- The CLI emits: `system` (init: session_id, effective model, cwd, tools, slash_commands, mcp_servers, permission mode), `assistant`/`user` turns with content blocks (text / `tool_use` / `tool_result`), and a final `result` (cost, usage, duration).
- `aig-ipc` normalizes all of this into one `AppEvent` enum that the UI renders — the same enum is produced by the **JSONL replay path**, so live sessions and historical sessions render through identical code.
- **Attach mode:** sessions started in a terminal are tailed from their `.jsonl` via `notify` — you get a live, read-only view of CLI sessions running anywhere on the machine.
- Crash/kill handling: driver detects child exit, surfaces stderr, offers restart. Ctrl-C in GUI sends a user-turn interrupt or kills the process; never SIGKILL by default (leaves session in a resumable state).

## 5. Normalized Event / Data Model

```rust
enum AppEvent {
    SessionStarted { meta }, TurnStarted, Delta { text },   // streaming
    TextBlock { id, markdown }, ToolUse { id, name, input },
    ToolResult { id, content, is_error }, ThinkingBlock { .. },
    TurnFinished { usage: TokenUsage, cost, duration },
    SystemNotice { .. }, PermissionRequest { tool, input },
    Error { recoverable: bool, message, stderr_tail },
}
```

## 6. UI Layout

```
┌──────────────────────────────────────────────────────────────────────────┐
│ Toolbar: [+ New Session] [Project ▾] [Model ▾] [⌘K palette] [⚙ Prefs] [🎨]│
├───────────────┬──────────────────────────────────────────────────────────┤
│ SESSIONS      │  Session view (tabs: multiple sessions can be open)      │
│ ▾ ~/AIG       │ ┌────────────────────────────────────────────────────┐  │
│   ● live (2)  │ │ ▸ user    "Fix the login flake"          12:01     │  │
│   session-a   │ │ ▾ assistant (sonnet)                    12:01     │  │
│   session-b   │ │ │  markdown w/ syntax-colored code,        │  │
│ ▾ ~/other-prj │ │ │  foldable blocks, copy buttons           │  │
│   session-c   │ │ │  ▾ Edit  src/main.rs  [diff ▸] (+42 −7)  │  │
│ ▸ ~/third     │ │ │  ▸ Read  3 files                       │  │
│ ────────────  │ │ └────────────────────────────────────────────────────┘  │
│ [Sessions]    │ ┌────────────────────────────────────────────────────┐  │
│ [Search ⌘⇧F]  │ │ │ Prompt: markdown editor, @-file mentions,         │  │
│               │ │ │ image paste, /command autocomplete      [Send ⇧⏎] │ │
└───────────────┴─┴────────────────────────────────────────────────────┴──┘
  Status bar: model · tokens (context meter ▓▓▓░░ 61k/200k) · cost · git branch
```

- **Left sidebar:** projects as collapsible groups (decoded from `~/.claude/projects/`), each session showing its summary title, relative time, model badge, and a "live" pulse indicator (actively being written). Sort/group options: by folder (default), by recency, flat. Context menu: open, resume, fork, rename-alias, export, delete (moves file to trash, never hard-delete without confirm).
- **Sidebar tabs:** Sessions / Search / Ecosystem quick-view.
- **Command palette (⌘K/Ctrl+K):** fuzzy actions — switch session, resume, new session in project X, change model, toggle theme, jump to project.
- **Prompt editor:** multi-line markdown, `@path` completion against the project workspace, `/` slash-command autocomplete fed by the discovered command list, image paste/attach, Shift+Enter send / Enter newline (configurable).

## 7. Feature List (tiered — MVP is the floor, not the goal)

**Tier 0 — MVP (first usable release)**
1. Session browser: projects auto-discovered, grouped, sortable, live-refreshed via file watcher
2. Session viewer: read-only replay of any historical session, rendered identically to live chat
3. Live chat: spawn fresh sessions and **resume** existing ones through the stream-json driver
4. Attach mode: watch CLI sessions started elsewhere
5. Rendering: full markdown (headings, lists, tables, links, blockquotes, inline code), syntax-highlighted code blocks with copy button, tool calls/results as collapsible cards, thinking blocks folded by default
6. Model picker: effective model + config-derived options (incl. custom `ANTHROPIC_BASE_URL` endpoints, Bedrock/Vertex indicator)
7. Preferences window — the **Ecosystem Inspector** (§8)
8. Themes: dark + light builtin, live switch, hot-reloadable custom theme files
9. Token usage + cost per turn/session (from `result` events), context-window meter in status bar
10. `@`-file mentions, slash-command autocomplete, image attach — **done**: typing `/` at the start of either composer (live chat, session resume) pops up the ecosystem's slash commands (name + description); typing `@` anywhere pops up file-mention completion against the chat's cwd (BFS walk, alphabetical, skips dot-entries/dependency/build dirs, capped at 1500 entries, prefix-ranked, max 10 rows, scanned once per trigger). The popup renders above the composer, wins Up/Down/Enter/Tab/Escape over send and history recall, and Enter on an already-complete token falls through to send. A 📎 button stages images (png/jpeg/gif/webp, 5 MiB API cap, localized errors) as removable 🖼 chips; on send the turn goes out as a block-array user message (text + base64 image sources) and the images render optimistically inline. The session-resume composer carries its staged images into the live chat.
11. Keyboard-first navigation, ⌘K palette

**Tier 1 — Power features**
12. Message/section **folding everywhere** (tool runs, thinking, long outputs) — better than CLI: fold-by-type, fold-all/expand-all, sticky "jump to next tool call" navigation, minimap of a session; consecutive bookkeeping lines (system notices, hook summaries, turn timings) merge into ONE folded "System · N messages" group so a burst of 20 system lines takes a single row; per-type visibility preferences (hide system/thinking/results/commands entirely, persisted in the app config, Preferences → General)
13. **Diff viewer** for `Edit`/`Write`/`NotebookEdit` tool calls: side-by-side/unified, syntax-colored, "open file at location" jump
14. Full-text **search across all sessions** (tantivy: message text, tool inputs, filenames; filters by project/date/model) — **done**: `aig-search` crate (one document per user/assistant/tool piece with session/uuid/role/project/model/timestamp fields, incremental per-session resync, retire, phrase/wildcard queries via tantivy's query language with a literal-phrase fallback for stray syntax); the search panel runs through the index and offers project / role / model / date-preset filters; hits keep the jump-to-entry highlight flow. Indexing runs on a background worker thread (sync changed transcripts + query execution off the UI thread, async results applied a frame later with stale-reply dropping), so very large histories never stall a frame
15. Session **fork** ("copy conversation to new session" via `--resume` + new session dir handling), session export (Markdown, HTML, JSONL), share/copy-as-markdown
16. Multi-tab sessions; split view comparing two sessions; branch/parallel sessions per project
17. Permission UX: per-request allow/deny cards surfacing CLI permission prompts, tool allowlist editor writing `settings.local.json` (validated, with diff preview of what will change) — **done**: Preferences → Permissions edits `permissions.allow/deny/ask` for user settings or any indexed project's `settings.local.json`, preserving all other keys, with rule validation, rule-level diff preview, backup and atomic write. Live chats spawn with `--permission-prompt-tool stdio`, so tool calls matching no rule arrive as `can_use_tool` control requests rendered as an in-app permission card (tool name, key input, rule suggestions, foldable full input; Allow runs the tool with its original input, Deny feeds "User declined" back to the model); unhandled control-request subtypes get an error response so the CLI can never hang on a prompt
18. Settings editor: structured editing of `settings.json` / `.claude.json` (JSON-schema-validated, atomic write, backup + one-click revert)
19. Prompt history per project (from `.claude.json` history) with recall — **done**: both composers load the CLI's own `projects[<path>].history` plus prompts sent through AIG; Up recalls (only when the buffer is empty or already browsing), Down walks back to the saved draft, editing a recalled prompt exits browse mode
20. Custom themes as shareable files; per-project theme override
21. Image rendering inline in sessions (user attachments, screenshots from tools)
22. Hooks runner status (zellij hooks show firing in a debug pane), statusline preview
23. Subagent (`isSidechain`) traces rendered as indented collapsible trees under the parent turn
24. **Attention system**: when a turn finishes, a driver error occurs, or a watched (attach-mode) session grows **while that view is not the focused one**, the session is marked for attention — colored badge/dot with unseen-turn count on its tab and sidebar entry; when the AIG window itself is unfocused, additionally a native window attention request (taskbar/dock flash). Markers clear when the view becomes active and the window is focused. Growth caused by a live chat the user is actively watching (resume) does not count. OS-native desktop notifications on turn completion as an opt-in extra (honoring existing Notification hooks is bonus).

**Tier 2 — Depth**
25. Token-level streaming (`--include-partial-messages`) with smooth progressive rendering — **done**: every live chat spawns the CLI with `--include-partial-messages`; `content_block_delta`/`text_delta` stream events arrive as `AppEvent::Delta` and append to a per-tab `streaming_text` shown under the transcript while the turn runs — complete blocks render as full markdown and the trailing partial line renders raw (so code blocks and lists snap in only when closed), and the buffer clears the moment the real assistant entry lands (or the turn finishes), so nothing renders twice.
26. Background/detached session management (start, monitor, kill from tray) — **done**: closing a running chat asks per tab (detach / stop / cancel; a ⏏ button detaches directly); detached chats keep their CLI alive and show in a "background" strip in the tab bar (click re-opens, × stops). The system tray lists background sessions with open/stop, plus Show AIG and Quit (which also exits while hidden); left-click shows the window. Close-to-tray: while the tray is available and the pref is on (default), closing the window hides it instead of quitting, and the app keeps ticking on a 200ms repaint so background sessions stay live. Backends are cfg-gated: Linux ksni 0.3 (pure Rust, DBus SNI; no watcher → Preferences reports "tray unavailable" and everything else works), Windows tray-icon 0.28 (native; type-checked against x86_64-pc-windows-msvc — the full Windows tree still can't be cross-compiled from this machine because tantivy's zstd needs MSVC/mingw). Chat tabs carry stable ids so tray commands survive index shifts
27. Offline session analytics: cost/day, tokens by project, tool-usage histogram — **done**: `SessionStats` extracted per session during the index scan (`cost-state` snapshots — the CLI's cumulative accounting with `totalCostUSD`/`modelUsage`/`totalLinesAdded` — override per-turn `result`-line sums when present; tool calls from `tool_use` blocks) and aggregated into the Dashboard (roadmap 29)
28. Bookmarks/pins on messages; per-session notes — **done**: ★/☆ gutter toggle on user and assistant bubbles, a notes/bookmarks panel (toolbar `★ N` button in the session view, info row in live chats) with a free-form notes draft and a bookmark jump list that highlights and scrolls to the message. Persisted per session id in `annotations.json` (same store pattern as folds) and shared between replay tabs and live chats; saved automatically on divergence — no save button. Everything renders inside narrow windows (star rows lay their bubble out top-down so labels still wrap)
29. Multi-project dashboard (cards per project: last activity, spend, open TODOs) — **done**: Dashboard central view (palette action + welcome-screen button): headline spend/token/code-line totals, cost-per-day bar chart (hover for exact day), tool-usage histogram, per-project cards (sessions, spend, tokens, open TODOs, last activity) sorted by spend. Open-TODO counts come from the session's latest TodoWrite state (pending/in_progress items; the CLI rewrites the whole list on every call, so the last call is current) extracted in the same index scan and summed per project on the cards. Everything renders inside windows down to ~200px (labels truncate, rows wrap)
30. i18n (en + ko initial), accessibility pass (screen-reader labels, high-contrast theme, font scaling), portable mode (portable config dir) — **done**: a type-checked `Strings` table (`i18n.rs`, EN + KO statics — a missing field is a compile error) with parameterized methods for counts/plurals; every surface (top bar, sidebar, search, palette, dashboard, chat/session views, permission cards, annotations panel, Preferences incl. tab names) reads it through `AigState::t()`, so the Preferences language row (English / 한국어, persisted as `lang` in config.json, default from the system locale via LANG/LC_ALL) applies the next frame. Indexed lists (prefs tabs, date presets) store only the index so translations never invalidate saved filters. A11y: `WidgetInfo::labeled` names on every icon-only control (tool jumps, detach, bookmark stars, panel toggles, zoom buttons). Text scaling: `ctx.zoom_factor()` is the single source of truth (Ctrl+scroll / Ctrl+=/-/0 native, Preferences A−/A+/Reset), persisted clamped 0.75–2.5. Portable mode: a `portable` marker file next to the binary redirects `AppConfig::config_dir()` (config.json/folds.json/annotations.json); the storage location is shown in Preferences
31. Optional update checker (opt-in, privacy-respecting) — **done**: off by default ("Check for updates on startup" in Preferences → General). One plain HTTPS GET per source, nothing is sent anywhere: the claude CLI is compared against the npm registry's `@anthropic-ai/claude-code/latest`, and AIG itself against a user-configured release URL (JSON with `version` or GitHub-style `tag_name`; blank = that half stays off). Fetching runs on a background thread through the system's own tooling (curl on Unix, PowerShell Invoke-WebRequest on Windows) with a hard 8s deadline — no HTTP/TLS stack in the binary. Results appear in the About tab (up-to-date / available / failed per source) and as a status-bar line when something is new; a "Check now" button re-runs it on demand. Version comparison is numeric per dot-segment (2.10 > 2.9), persisted in config.json (`checkUpdates`, `updateUrl`)

## 8. The Ecosystem Inspector (Preferences window)

Tabs, all **read-only unless explicitly an editor**:

1. **Models** — effective model per scope (user/project), how it was resolved (setting vs env vs default), custom endpoints (base URL, masked token presence), Bedrock/Vertex status, small-fast model, with a "test" that spawns a one-line `claude -p` ping showing latency — **done** (Test button on a background thread, 60s hard deadline since cold CLI starts can take tens of seconds; shows ✓ reply · Ns or the trimmed stderr on failure).
2. **Skills** — cards: name, description, source (user / project / plugin X), frontmatter metadata, "open SKILL.md", and an inline markdown preview of the skill body.
3. **MCP servers** — name, transport (stdio/HTTP/SSE), command/URL, source (user/project/`.mcp.json`), **live connection status** (from init event / `claude mcp list`), tool list per server, enable state — **status + tool lists done**: per-card chips (✓ Connected / ✗ failed / ⏸ pending approval / Not checked) from a user-initiated "Check connections" button that runs `claude mcp list` on a background thread (120s deadline — it actually starts every server, so it is never automatic), plus the init-message status for GUI-started sessions. Tool lists come from live sessions' init `mcp_servers` (parsed leniently: bare names or objects with name/status/tools, tool items strings or objects), merged across live chats (tools union, status kept) and shown as a folded "N tools" list on each server card; servers a live session reported but the config scan missed (plugin-provided, configured post-scan) get their own "[live session]" cards. Enable toggles remain future work (the CLI has no supported way to toggle from outside a session).
4. **Plugins** — installed plugins, version, marketplace origin, what they contribute (commands/skills/agents/hooks), enabled toggles reflecting the CLI's own registry.
5. **Slash commands** — built-in + custom, with argument hints parsed from frontmatter.
6. **Subagents** — from `~/.claude/agents/` + project + plugins.
7. **Hooks** — event, matcher, command, fire log — **done**: configured hooks from merged settings, plus the fire log — hook runs recorded in open sessions and live chats (`system/subtype:*hook*`, `attachment/type:*hook*`), newest first, capped at 20. Rows are enriched with what the CLI actually records: hook event, duration in ms, exit code, and a folded "Details" section with the exact command and captured stdout/stderr (trimmed to 600 chars).
8. **Settings** — structured tree of merged effective settings with provenance ("this value comes from project local settings"), plus the validated editor. — **provenance done**: below the merged JSON, a per-key table — dot-joined paths (`permissions.allow`) with the effective file (project-local amber / project accent / user dim) and what it overrides (`overrides user settings`); the map is built in the same load pass from the three source files, precedence-ordered, absent keys omitted.
9. **About** — CLI version detected (`claude --version`), GUI version, data dir locations, cache management (index rebuild) — **done**: search-index stats (sessions · documents indexed) plus a "Rebuild index" button that discards the index and re-reads every transcript from scratch on the worker thread (the trailing Stats reply clears the in-flight state); stats are asked for lazily on first view.

## 9. Rendering & Theming Details

- **Markdown pipeline:** pulldown-cmark parse → layout pass → cached `Arc<MarkdownLayout>` keyed by content hash; re-layout only on resize/theme change. Streaming deltas append at block level so partial renders stay cheap. — **parse cache done**: parsed event streams are cached as `Arc<Vec<Event>>` keyed by a 64-bit content hash (512 entries / 4 MiB bound, LRU with hit-refresh), so a message still on screen is never re-parsed each frame; egui's internal galley cache already covers the text-shaping half, and resize/theme changes naturally reflow because layout happens per frame against the cached events.
- **Syntax highlighting:** syntect with a curated theme set; highlight results cached; long code blocks (>2k lines) virtualized with line-range highlighting on demand. — **virtualization done**: blocks ≥ 2k lines switch to `ScrollArea::show_rows` (capped at 16 rows of height, both-axis scrolling) so only the visible row range is laid out per frame — a pasted 50k-line log costs the same as a screenful; the horizontal extent is precomputed from the widest cached line so the scrollbar doesn't jump, and the shared per-line renderer keeps the inline path (selection, copy) unchanged.
- **Folding:** every block (thinking, tool_use, tool_result, code) is a collapsible unit with persisted per-session fold state (folds.json in the AIG config dir; collapsibles start folded like claude-cli, only user-opened ids are stored); "smart defaults" (e.g., `Read` results collapsed past 20 lines, thinking always collapsed after completion).
- **Theme system:** single `Theme` struct (colors, fonts, spacing, corner radii) serialized as TOML in `~/.aig/themes/*.toml` (plus builtins); file-watcher hot reload; syntax themes mapped in (syntax dark/light variants per theme). Ship: Midnight (default dark), Daylight, Solarized D/L, Gruvbox D/L, Tokyo Night, Nord, High-Contrast. — **custom themes done**: flat `key = value` TOML (hand-parsed — no TOML dependency in the binary; colors `#rrggbb`, lenient: unknown keys ignored, missing keys fall back to Midnight) in `<config dir>/themes/*.toml`; the Theme tab lists them with the same mini-preview cards, "Export current theme…" writes the active theme as a starting point, and "Open themes folder" creates+reveals the dir. Hot reload = a metadata-only dir check at most every 2s (no watcher thread); Theme now derives PartialEq so an edited color reapplies even when the name is unchanged. Selection persists as `customTheme` in config.json and falls back to the builtin when the file disappears.
- Font fallback configured for emoji + CJK so tool output with unicode never renders tofu.

## 10. Cross-Platform Notes

- **Linux:** X11 + Wayland via winit; .deb/.rpm/AppImage/flatpak; follow XDG dirs; DBus notifications.
- **Windows:** MSVC toolchain; WiX/MSIX installer; `known_folder` paths (`%USERPROFILE%\.claude` — CLI uses the same location); proper UTF-16 path handling; console-less subprocess spawning with `CREATE_NO_WINDOW`; `notify` → ReadDirectoryChangesW.
- **Project-path encoding differs per-OS** (drive letters on Windows vs POSIX paths); the decoder is written per-OS with fixtures (Phase 0).
- CI: GitHub Actions matrix (ubuntu + windows), cargo clippy -D warnings, `cargo nextest`, golden-fixture tests, and a screenshot-diff test per widget (soft-fail).

## 11. Roadmap

| Phase | Deliverable | Exit criteria |
|---|---|---|
| **0. Spike** (½–1 wk) | Format-lock doc + fixtures (JSONL samples, stream-json transcript, plugins/skills layout per OS); repo scaffold, CI green | Parsers round-trip fixtures on both OSes |
| **1. Skeleton + Browser** (1–2 wks) | aig-core sessions/config, sidebar with project grouping, live file watching, read-only session viewer with markdown+code rendering | Browse & read every real session on your machine |
| **2. Live chat** (2 wks) | aig-ipc driver, new/resume/attach, prompt editor, model picker, status bar usage | Full conversation through GUI, resumable |
| **3. Ecosystem Inspector** (1–2 wks) | All §8 tabs read-only; model resolution provenance | Every skill/MCP/plugin/hook/command visible |
| **4. Rendering polish** (2 wks) | Folding system, diff viewer, themes + hot reload, command palette, search-across-sessions v1 | Visibly better than terminal |
| **5. Power tier** (2–3 wks) | Fork/export, settings editor, permission cards, subagent trees, split view | Tier 1 complete |
| **6. Hardening & packaging** (1–2 wks) | Analytics, i18n, a11y, installers both OSes, crash telemetry (opt-in/off) | 1.0 |
| **7. Multi-backend: opencode** (later stage) | Support opencode V2 as a second backend, the same way AIG reuses claude-cli today — behind one abstraction so session browsing, folding, search and the ecosystem inspector work against both. Investigation is already **done**: the integration surface is mapped in detail in §15 (opencode V2 is a client-server system with a documented HTTP API that covers every AIG feature 1:1 — sessions, paging, prompts, event-stream token deltas, permission requests, fork/compact, context meter, diffs, and the whole ecosystem). | PoC gate: proof-of-concept sidebar listing real opencode sessions read-only, rendered in the existing viewer (§15.4 step 1) |

## 12. Risks & Mitigations

| Risk | Mitigation |
|---|---|
| CLI format drift between versions | Lenient parsers, golden fixtures, unknown-fields tolerated, "raw JSON" fallback renderer; pin `claude --version` in CI matrix |
| `--input-format stream-json` behavior changes / permission prompts block stdin | Feature-detect in Phase 0; fallback: drive via `--print` per-turn and read the appended JSONL; worst case GUI degrades to "composer + live viewer" |
| Path encoding / cross-OS session discovery edge cases | Per-OS fixtures + fallback: if decode fails, also index the `cwd` field *inside* the first JSONL line (ground truth) |
| egui "looks like a debug tool" | Dedicated design-system pass in Phase 4 (spacing scale, custom font stack, careful color tokens); screenshot-diff CI |
| Memory blowup on huge sessions | Lazy block parsing + LRU + virtualized lists; hard budget test with a 50MB JSONL fixture |
| Killing a live session corrupts state | Graceful shutdown; sessions are append-only JSONL so risk is inherently low |

## 13. Locked Decisions

- **Toolkit:** egui (eframe) with winit/wgpu — single static binary per platform, GPU-rendered, lazy-parsed session data for low memory.
- **Integration depth:** full stream-json driver — the GUI spawns/resumes sessions, sends prompts via stdin IPC, *and* passively tails terminal-started sessions through the file watcher. All three paths (live IPC, tail-attach, historical replay) feed the same normalized `AppEvent` model, so they render identically.

## 14. Differentiators to protect during implementation

1. **Attach mode** — live read-only views of claude sessions running in any terminal on the machine. Cheap to build (just `notify` + the replay parser), but no other GUI does it.
2. **Model provenance** — showing *how* the effective model was resolved (setting vs env vs custom `ANTHROPIC_BASE_URL` endpoint vs Bedrock/Vertex), not just which model it is. Critical for the custom-models requirement.
3. **Folding/UX as a first-class Phase 4 deliverable** — that's where the GUI beats the terminal: fold-by-type, diff viewer for `Edit`/`Write` calls, subagent trees, minimap navigation.
4. **Ecosystem Inspector in Phase 3** — skills, MCPs (with live connection status), plugins, hooks, slash commands, subagents, and the merged-settings provenance tree.

## 15. Multi-backend: opencode (V2)

AIG's long-term goal is to work with **opencode** the same way it reuses claude-cli today: one UI, two backends. The integration surface has been investigated (against the V2 docs and a live `opencode 2.3.0` background service — endpoint list below is verified, not speculative).

### 15.1 Why opencode is a *cleaner* backend than claude-cli

opencode V2 is a client-server system: a shared background service owns sessions, configuration, plugins, permissions, and tool execution, and exposes a documented HTTP API (OpenAPI at `/openapi.json`; 139 endpoints in 2.3.0). Where AIG-claude is a process supervisor + reverse-engineered file format + stream-json protocol, AIG-opencode is **just an API client**:

| AIG feature (claude today) | opencode API (verified) |
|---|---|
| Session index (~/.claude/projects JSONL scan + watcher) | `GET /api/session` (list), `GET /api/session/{id}`; project grouping via session project info |
| Replay/transcript parsing | `GET /api/session/{id}/message` (paged) + `/message/{id}` — no file format to parse |
| Live driver (spawn CLI, stream-json stdin/stdout) | `POST /api/session/{id}/prompt`; no process to manage, sessions persist server-side |
| `--include-partial-messages` token deltas | `GET /api/event` — the service event bus (deltas, turn lifecycle, everything) |
| Resume via `--resume`, fork via new-session-dir handling | `POST /api/session/{id}/fork` (native), `POST /api/session/{id}/compact`, `/command`, `/move`, `/interrupt`, `/background` |
| Permission cards (can_use_tool control protocol) | `GET /api/permission/request` + `POST /api/session/{id}/permission/{requestID}/reply` |
| Context-window meter (usage from result events) | `GET /api/session/{id}/context` |
| Diff viewer (Edit/Write payload diffs) | `GET /api/session/{id}/diff` |
| Ecosystem scan (~/.claude parsing) | `GET /api/agent`, `/api/command`, `/api/mcp` (with tool lists), `/api/plugin`, `/api/config` (effective merged config → provenance), `/api/model` + `/api/model/default` + `/api/provider` (model picker + provenance), `/api/project` |
| Export (we generate MD/HTML ourselves) | `GET /api/experimental/session/{id}/export`, session stats, usage limits (experimental — may move) |

### 15.2 Architecture: one abstraction, two implementations

Introduce a backend boundary in aig-core/aig-ipc; everything above it stays shared:

- **SessionSource** (list / read / watch): claude = filesystem scan + `notify` watcher (current code); opencode = HTTP list + message paging, with the event bus for change notifications. Note: opencode sessions live in its data dir behind an internal database the docs say **not** to read directly — browsing goes through the API, and there is no file-based attach mode for opencode (the event bus replaces it).
- **ChatDriver** (send / stream / interrupt / permissions): claude = spawned CLI with stream-json (current `aig-ipc::Driver`); opencode = HTTP prompt posts + `GET /api/event` subscription.
- **EcoSource** (skills/commands/agents/MCP/plugins/models/settings): claude = parsed `~/.claude` tree (current `Ecosystem::scan`); opencode = HTTP endpoints + config files (`~/.config/opencode/opencode.json(c)` global; `opencode.json(c)` / `.opencode/opencode.json(c)` per project, ancestor-merged, hot-reloaded on save — same two-layer merge story we already render provenance for).
- **Shared, untouched:** the `TranscriptEntry`/`ContentBlock` model, all rendering, folding, diffs, bookmarks, search (tantivy index fed through the boundary), themes, i18n. A per-entry backend tag keeps search/export uniform. Fold/bookmark keys stay session-id-scoped, so they work for both.

### 15.3 New dependencies & service discovery (decision points)

- **HTTP client + SSE:** required for the opencode backend; AIG has none today. Preference: a small blocking client (ureq-class) used from the existing background-thread + handoff pattern, with a hand-rolled SSE line parser (same philosophy as the hand-rolled TOML). **Ask before adding.**
- **Service discovery:** connect to the shared background service the TUI uses (`opencode service status`, `GET /api/info` → version + URL). Investigate how `opencode api` discovers/starts the service; worst case shell out to `opencode api` exactly like we shell out to `claude` today.
- **MCP OAuth:** opencode MCP servers can use OAuth; AIG must never handle credentials itself — report "awaiting sign-in" from connection status and let the user authenticate through opencode's own UI.

### 15.4 Phasing (PoC gate first)

1. **PoC (the §11 Phase 7 exit criteria):** read-only sidebar listing real opencode sessions (`GET /api/session` + message paging), rendered in the existing viewer. Go/no-go. **DONE** — new `aig-opencode` crate (transport via `opencode api`, lenient model, conversions to the shared summary/transcript model), background listing in the sidebar under an "opencode" section, opening loads messages through the API, delete goes through `DELETE /api/session/{id}` behind the same confirmation as claude.
2. **Live chat:** prompt + event stream (token deltas → `AppEvent::Delta`, identical progressive rendering), interrupt, permission cards. **DONE** — no process is spawned (the service IS the runtime): opencode "chats" are session views with API-driven composers. `POST /prompt` returns immediately (turns run on the service), so progress arrives by polling (~800 ms cadence while busy): cheap `session_info` change detection, tail fetches merged via `merge_tail` (replace from first overlapping id; a gap triggers a full reload). Interrupt via `POST /interrupt`, permission cards from `GET /api/permission/request` answered once/always/reject. The New-chat dialog gained a "Start opencode chat" button (`POST /api/session`). Error bodies printed by the CLI as `{"_tag": "…Error"}` with exit 0 are surfaced as errors.
3. **Ecosystem inspector** against the HTTP endpoints (agents/commands/MCP+tools/plugins/config-provenance/models); backend switcher in Preferences. **DONE** — Preferences restructured into two-level sections: General | Claude | opencode | Theme | About, with per-section subtab strips (the old flat 12-tab strip became the Claude section's 9 tabs). The opencode section shows Agents (persona, mode, model, permission rules colored allow/ask/deny), Models (the `GET /api/model` catalogue — provider reference, type, status, context/output limits, capabilities, reasoning variants, price; the `GET /api/model/default` pick called out), Commands, MCP servers (connection status), Plugins (source + load state), and the Config provenance chain (files/directories outermost-first, parsed documents foldable as JSON). One background fetch gathers all six catalogues (10 s staleness, refetch on section entry); each degrades independently — only a total failure (service unreachable) shows the error note.
4. **Fork/compact/commands/context meter/diff viewer** fed by the native endpoints. **DONE** — *Context meter*: the oc composer shows model, a progress bar of the context the last turn consumed against the model's window (from the `GET /api/model` catalogue, matched by the session's model with a default-model fallback; warning color ≥ 90%), generated tokens and session cost. Usage = the latest assistant message's `input + cache.read` (verified live: that is the full prompt the model saw), seeded at session open and refreshed by every poll that fetched messages. *Diff viewer*: `edit_payload` widened — tool names match case-insensitively, both key spellings tried (opencode's lowercase `edit`/`write` camelCase vs claude's `Edit`/`Write` snake_case), so opencode edits render as real diffs. *Fork*: the session toolbar's existing Fork button (and Ctrl+D) branches by backend — opencode forks via `POST /fork` (verified live: returns the new session, "… (fork #1)" title), which opens through the created-slot handoff. *Compact*: a toolbar button (disabled while busy) posts `POST /compact` and kicks the poll loop — the summarization runs like a turn and the compaction message lands in the transcript. *Commands*: composer text starting with `/` routes to `POST /command` (name + args), running like a turn; unknown names surface the service error under the composer.
5. **Search:** index opencode messages through the boundary (no file access) — the tantivy layer stays as-is. **DONE** — the search worker's universe is now both backends: `AigState::all_session_summaries()` feeds the claude file index and the opencode service scan into the same syncs, rebuilds, stats and result mapping. `sync_index` loads per backend (`load_transcript` for claude files; `aig_opencode::messages` + `transcript_entries` for service sessions — the API is the only boundary); a failed load skips the session so the next sync retries instead of caching an empty index. Staleness key generalized in `aig-search`: file-less sessions (size 0) key on their service-side `modified` time, which live sessions bump continuously. The project filter offers both backends' projects; opencode hits carry the backend label and open/jump through the already backend-dispatched `open_session_and_jump`.
