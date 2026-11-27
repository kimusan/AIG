# AIG — a native GUI for claude code

A fast, cross-platform (Linux/Windows) desktop frontend for the existing
`claude` CLI. It reuses everything the CLI already has — config, auth, models
(including custom endpoints), skills, MCP servers, plugins, hooks, and the
on-disk session history — and adds what a terminal can't do well: a
project-grouped session browser, rich rendering, folding, diffs, and theming.

See `AIG-PLAN.md` for the full design and roadmap.

## Status

**Phases 0–2 complete, Phase 4 features landing:**

- ✅ Session browser: all sessions under `~/.claude/projects`, grouped by
  project folder (authoritative via the `cwd` field inside each transcript,
  with a per-OS heuristic decode fallback), **auto-refreshing** via a file
  watcher (inotify / ReadDirectoryChangesW) with debounced rescans
- ✅ Attach mode: open sessions live-reload as their transcripts grow;
  actively-written sessions show a "● live" indicator
- ✅ Session viewer: full transcript replay with markdown rendering,
  syntect syntax highlighting, collapsible tool calls / results / thinking
  blocks, subagent traces, fold-all / unfold-all
- ✅ Diff viewer: `Edit`/`NotebookEdit` calls render colored unified diffs
  (+/− counts in the title); `Write` renders the new content as code
- ✅ Live chat: spawns `claude --output-format stream-json --input-format
  stream-json --include-partial-messages`, streaming deltas, per-turn cost /
  token accounting, interrupt; native folder picker + known-project
  quick-picks when starting a chat
- ✅ Command palette (Ctrl+K): fuzzy-searchable actions, projects, sessions
- ✅ Search: full-text search across all indexed sessions with snippets
- ✅ Export: any session to a standalone Markdown file
- ✅ Fork: resume any conversation in a new live session via
  `--fork-session` (original transcript untouched)
- ✅ Split view: compare any two sessions side by side, per-side folding
  and scrolling
- ✅ Inline images: transcript image blocks decode and render in place
  (PNG/JPEG/GIF/WebP)
- ✅ Settings editor: validated JSON editing of user `settings.json` with
  `.bak` backup and atomic replace
- ✅ Ecosystem Inspector (Preferences): models (with resolution provenance),
  skills, MCP servers, plugins, slash commands, subagents, hooks, merged
  settings, CLI version (nvm-aware detection)
- ✅ 8 builtin themes, instant switching
- ✅ CI: fmt + clippy + tests + release build on Linux and Windows
- 🚧 Search index (tantivy — current scan is fine to a few hundred
  sessions) — see the roadmap in `AIG-PLAN.md`

## Layout

```
crates/
  aig-core    pure logic: paths, session JSONL parsing, config, ecosystem
  aig-ipc     claude process driver (stream-json over stdin/stdout)
  aig-render  egui widgets: themes, markdown, syntax-highlighted code
  aig-app     the GUI (session browser, chat, preferences)
fixtures/     golden transcript + stream-json fixtures (format lock)
```

## Build & run

```sh
cargo run            # debug
cargo run --release  # fast
cargo test           # unit + headless render tests
```

Requirements: Rust 1.85+, a working GPU or software GL stack (egui renders
via glow). The `claude` CLI is autodetected on PATH; live chat is disabled
with a notice when it is missing.

## Design principles

- The CLI is the source of truth: the GUI only *reads* config and *drives*
  the CLI process. No API keys, no re-implemented agent loop.
- Lenient parsing: unknown transcript fields and line types degrade to a
  raw-JSON view, never a crash — CLI versions can drift freely.
- Zero parse work on the render thread for anything big (background runtime,
  channels, repaint-on-event).
