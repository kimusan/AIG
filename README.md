# AIG — a native GUI for claude code & opencode

A fast, native, cross-platform (Linux/Windows) desktop frontend for the
existing `claude` CLI **and** the `opencode` background service. It reuses
everything the CLIs already have — config, auth, models (including custom
endpoints), skills, MCP servers, plugins, hooks, and the on-disk session
history — and adds what a terminal can't do well: a project-grouped session
browser, rich rendering, folding, diffs, full-text search, and theming.
No Electron, no webview: one GPU-rendered binary (~15 MB) with near-zero
idle CPU and memory.

Both backends are first-class: browse, replay, and **chat live** with
`claude` (spawned via its stream-json protocol) or with `opencode`
(driven through its HTTP API), side by side in the same UI.

See `AIG-PLAN.md` for the full design document and feature-by-feature
implementation notes.

## Installation

### From GitHub releases (recommended)

Grab the latest archive from the
[releases page](https://github.com/kimusan/AIG/releases):

| File | Platform |
|---|---|
| `aig-<version>-x86_64-linux-musl.tar.gz` | Linux (x86_64) — **static**, runs on any distro |
| `aig-<version>-x86_64-linux.tar.gz` | Linux (x86_64, glibc) |
| `aig-<version>-x86_64-windows.zip` | Windows (x86_64) |

**Linux:**

```sh
tar xzf aig-*-x86_64-linux-*.tar.gz
./aig
```

Prefer the **musl** download (`-x86_64-linux-musl.tar.gz`): it is fully
statically linked, needs **no glibc at all**, and runs on any x86_64
Linux — old or new. All X11/Wayland/GL libraries are loaded at runtime
from the machine it runs on, so any desktop session works.

The glibc build (`-x86_64-linux.tar.gz`) is built on Ubuntu 24.04 and
needs **glibc ≥ 2.39** (Ubuntu 24.04+, Debian 13+, Fedora 40+, Arch,
openSUSE Tumbleweed). On anything older, use the musl build instead.

**Windows:** extract the zip and run `aig.exe` (no console window, no
installer, no registry entries).

**Portable mode:** by default AIG stores its own settings in the standard
per-OS config dir (`~/.config/aig` on Linux, `%APPDATA%\aig` on Windows).
To keep everything next to the binary instead, create an empty file named
`portable` in the same directory.

### From source

```sh
git clone https://github.com/kimusan/AIG.git
cd AIG
cargo build --release    # binary at target/release/aig
cargo test               # unit + headless render tests
```

Requirements: Rust 1.85+ (Linux also needs the X11/Wayland dev libraries
that eframe links against: `libxkbcommon-dev libwayland-dev libxcb1-dev
libxrandr-dev libxi-dev libxcursor-dev libxinerama-dev`).

### Backends

AIG talks to two CLI ecosystems, each optional:

- **claude** — the `claude` binary on `PATH`. Autodetected at startup;
  live chat is disabled with a notice when missing. Sessions are read
  from `~/.claude/projects/` exactly as the CLI writes them.
- **opencode** — the `opencode` CLI on `PATH` (its shared background
  service is used through `opencode api`, exactly like the TUI does).
  Sessions, prompts, permissions, and the whole ecosystem go through the
  documented HTTP API; no credentials are ever handled by AIG. Note:
  the CLI itself must be installed and on PATH — the opencode **desktop
  app alone is not enough**, because AIG discovers the background
  service through the CLI. Installing the CLI attaches it to the same
  shared service (and the same sessions) the desktop app uses.

## Features

**Sessions**

- Project-grouped browser over every session on the machine
  (`~/.claude/projects` for claude, the opencode API for opencode), with
  auto-refresh via a file watcher / service polling and a "● live"
  indicator on actively-written sessions
- Full transcript replay rendered identically to live chat; multiple
  tabs; split-compare view for two sessions
- Attach mode: live read-only view of claude sessions started in any
  terminal
- Fork any conversation (claude: `--fork-session`; opencode: native
  `POST /fork`), export to Markdown, delete behind a confirmation
- Fold-all / unfold-all, per-type visibility filters, message bookmarks
  (★), per-session notes

**Live chat (both backends)**

- Spawn fresh sessions, resume existing ones, interrupt running turns
- Token-level streaming with progressive rendering, per-turn cost /
  token accounting
- Permission cards: tool calls without a matching allow rule arrive as
  in-app allow/deny cards (original or edited input; deny answers feed
  back to the model) — claude's `can_use_tool` protocol and opencode's
  permission requests alike
- `@`-file mentions with project-scoped completion, `/`-slash-command
  autocomplete, image attachments (png/jpeg/gif/webp), prompt history
  recall with ↑/↓
- opencode extras: context-window meter against the model's real limit,
  session compaction (native `/compact`), slash commands through the
  service
- Background/detached chats: closing a running tab detaches it; system
  tray lists background sessions, left-click shows the window

**Rendering**

- Markdown (tables, links, blockquotes), syntect syntax highlighting,
  copy buttons, collapsible tool calls / results / thinking blocks
- Colored unified diffs for `Edit`/`Write` calls from either backend
  (+/− counts in the title)
- Inline images, subagent traces as indented collapsible trees, merged
  bookkeeping-line groups, virtualized ≥2k-line code blocks
- 8 builtin themes + custom TOML themes with hot reload, Ctrl+scroll
  text zoom, English/한국어 UI, screen-reader labels on every
  icon-only control

**Search**

- Full-text search across **all sessions of both backends** (tantivy
  index, built incrementally on a background thread — huge histories
  never stall a frame), with project / role / model / date filters and
  jump-to-entry highlighting

**Ecosystem inspector (Preferences)**

- Claude: models with resolution provenance (setting vs env vs custom
  endpoint vs Bedrock/Vertex, one-click latency test), skills, MCP
  servers with live connection status and tool lists, plugins, slash
  commands, subagents, hooks with a fire log, merged-settings
  provenance, validated settings editors, search-index management
- opencode: agents (persona/model/permission rules), the model catalogue
  (limits, capabilities, variants, price), commands, MCP servers,
  plugins, config provenance chain
- Dashboard: spend/token/code-line totals, cost-per-day chart,
  tool-usage histogram, per-project cards with open TODOs

**Also**

- Command palette (Ctrl+K), F5 refresh, Ctrl+, preferences
- Optional update checker (off by default; AIG against a configurable
  release URL, the claude CLI against the npm registry — one plain HTTPS
  GET each, nothing phoned home)

## Keyboard shortcuts

| Keys | Action |
|---|---|
| `Ctrl+K` | Command palette (sessions, projects, actions) |
| `Ctrl+,` | Preferences |
| `Ctrl+Shift+F` | Focus search |
| `Ctrl+D` | Fork the open session |
| `Enter` / `Shift+Enter` | Send / newline in the composer |
| `↑` / `↓` (empty composer) | Recall prompt history |
| `Ctrl` `=` / `-` / `0` | Text zoom in / out / reset (also Ctrl+scroll) |
| `F5` | Rescan sessions |

## Layout

```
crates/
  aig-core      pure logic: paths, session JSONL parsing, config, ecosystem
  aig-ipc       claude process driver (stream-json over stdin/stdout)
  aig-opencode  opencode service client (via `opencode api`)
  aig-render    egui widgets: themes, markdown, syntax-highlighted code
  aig-search    tantivy full-text index over both backends' sessions
  aig-app       the GUI (session browser, chat, search, preferences)
fixtures/       golden transcript + stream-json fixtures (format lock)
```

## Design principles

- The CLIs are the source of truth: the GUI only *reads* config and
  *drives* the CLI process or service. No API keys, no re-implemented
  agent loop, no tokens ever read from opencode's auth storage.
- Lenient parsing: unknown transcript fields and line types degrade to a
  raw-JSON view, never a crash — CLI versions can drift freely.
- Zero parse work on the render thread for anything big (background
  runtime, channels, repaint-on-event).

## License

MIT
