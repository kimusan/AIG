//! Ecosystem discovery: skills, slash commands, subagents, MCP servers,
//! hooks, and plugins.
//!
//! All sources are read-only scans of the same directories claude-cli uses.
//! Everything is lenient: a malformed SKILL.md still shows up, just without
//! parsed frontmatter.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::ConfigSnapshot;
use crate::paths::ClaudePaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    User,
    Project,
    Plugin,
    BuiltIn,
    /// claude CLI "local" scope: stored per-project in the global state
    /// file (`~/.claude.json` → `projects[<dir>].mcpServers`), which is
    /// what `claude mcp add` writes by default.
    Local,
}

impl Source {
    pub fn label(&self) -> &'static str {
        match self {
            Source::User => "user",
            Source::Project => "project",
            Source::Plugin => "plugin",
            Source::BuiltIn => "builtin",
            Source::Local => "local",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub source: Source,
    pub path: PathBuf,
    pub body_preview: String,
}

#[derive(Debug, Clone)]
pub struct CommandInfo {
    pub name: String,
    pub description: String,
    pub source: Source,
    pub path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct SubagentInfo {
    pub name: String,
    pub description: String,
    pub source: Source,
    pub path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct McpServer {
    pub name: String,
    /// "stdio" | "http" | "sse" | "unknown"
    pub transport: String,
    /// command (stdio) or url (http/sse)
    pub endpoint: String,
    pub source: Source,
    pub raw: Value,
}

#[derive(Debug, Clone)]
pub struct HookInfo {
    pub event: String,
    pub matcher: String,
    pub command: String,
}

#[derive(Debug, Clone)]
pub struct PluginInfo {
    pub name: String,
    pub path: PathBuf,
    /// Things the plugin directory plausibly contributes.
    pub contributes: Vec<String>,
}

/// The full ecosystem snapshot for the Preferences / Ecosystem Inspector.
#[derive(Debug, Clone, Default)]
pub struct Ecosystem {
    pub skills: Vec<SkillInfo>,
    pub commands: Vec<CommandInfo>,
    pub subagents: Vec<SubagentInfo>,
    pub mcp: Vec<McpServer>,
    pub hooks: Vec<HookInfo>,
    pub plugins: Vec<PluginInfo>,
}

impl Ecosystem {
    /// Scan everything, for an optional current project directory.
    pub fn scan(paths: &ClaudePaths, project_dir: Option<&Path>, config: &ConfigSnapshot) -> Self {
        let mut eco = Ecosystem::default();

        // Skills: ~/.claude/skills/*/SKILL.md + <project>/.claude/skills/*
        scan_skills(&paths.skills_dir(), Source::User, &mut eco.skills);
        if let Some(dir) = project_dir {
            scan_skills(
                &dir.join(".claude/skills"),
                Source::Project,
                &mut eco.skills,
            );
        }

        // Slash commands: ~/.claude/commands/*.md + project + builtins from
        // settings `allowedTools`-adjacent discovery is not possible
        // statically; built-ins come from the live init message (aig-ipc).
        scan_commands(&paths.commands_dir(), Source::User, &mut eco.commands);
        if let Some(dir) = project_dir {
            scan_commands(
                &dir.join(".claude/commands"),
                Source::Project,
                &mut eco.commands,
            );
        }

        // Subagents: ~/.claude/agents/*.md + project
        scan_subagents(&paths.agents_dir(), Source::User, &mut eco.subagents);
        if let Some(dir) = project_dir {
            scan_subagents(
                &dir.join(".claude/agents"),
                Source::Project,
                &mut eco.subagents,
            );
        }

        // MCP: global state + project .mcp.json + project settings
        for (name, raw) in &config.global_mcp {
            eco.mcp.push(mcp_from_value(name, raw, Source::User));
        }
        if let Some(dir) = project_dir {
            if let Ok(text) = fs::read_to_string(dir.join(".mcp.json")) {
                if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&text) {
                    if let Some(servers) = map.get("mcpServers").and_then(|v| v.as_object()) {
                        for (name, raw) in servers {
                            eco.mcp.push(mcp_from_value(name, raw, Source::Project));
                        }
                    }
                }
            }
            if let Some(servers) = config
                .settings
                .get("mcpServers")
                .and_then(|v| v.as_object())
            {
                // merged settings include project scope
                for (name, raw) in servers {
                    if !eco.mcp.iter().any(|m| &m.name == name) {
                        eco.mcp.push(mcp_from_value(name, raw, Source::Project));
                    }
                }
            }
            // Local scope — the CLI's `claude mcp add` default — lives in
            // the global state file under projects[<dir>], a source the
            // scans above never see.
            for (name, raw) in local_mcp(&config.state, dir) {
                if !eco.mcp.iter().any(|m| m.name == name) {
                    eco.mcp.push(mcp_from_value(&name, &raw, Source::Local));
                }
            }
        }

        // Hooks: merged settings `hooks` block
        if let Some(hooks) = config.settings.get("hooks").and_then(|v| v.as_object()) {
            for (event, groups) in hooks {
                if let Some(arr) = groups.as_array() {
                    for group in arr {
                        let matcher = group
                            .get("matcher")
                            .and_then(|m| m.as_str())
                            .unwrap_or("")
                            .to_string();
                        if let Some(list) = group.get("hooks").and_then(|h| h.as_array()) {
                            for h in list {
                                if let Some(cmd) = h.get("command").and_then(|c| c.as_str()) {
                                    eco.hooks.push(HookInfo {
                                        event: event.clone(),
                                        matcher: matcher.clone(),
                                        command: cmd.to_string(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        // Plugins: directories under ~/.claude/plugins (marketplaces + cache).
        // Layout drifts between versions; we list what's there and infer
        // contributions from known subdirectory names.
        if paths.plugins_dir.is_dir() {
            let mut seen = BTreeMap::new();
            collect_plugins(&paths.plugins_dir, 0, &mut seen, &mut eco.plugins);
        }

        eco
    }
}

/// Local-scope MCP servers from the global state file
/// (`~/.claude.json`): `projects[<project dir>].mcpServers`. This is
/// where `claude mcp add` writes by default (scope "local"), keyed by
/// the un-encoded project path.
fn local_mcp(state: &Value, dir: &Path) -> Vec<(String, Value)> {
    let key = dir.to_string_lossy();
    state
        .get("projects")
        .and_then(|p| p.get(key.as_ref()))
        .and_then(|p| p.get("mcpServers"))
        .and_then(|v| v.as_object())
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

fn mcp_from_value(name: &str, raw: &Value, source: Source) -> McpServer {
    if let Some(cmd) = raw.get("command").and_then(|c| c.as_str()) {
        let args = raw
            .get("args")
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        McpServer {
            name: name.to_string(),
            transport: "stdio".into(),
            endpoint: format!("{cmd} {args}").trim().to_string(),
            source,
            raw: raw.clone(),
        }
    } else if let Some(url) = raw.get("url").and_then(|u| u.as_str()) {
        McpServer {
            name: name.to_string(),
            transport: raw
                .get("type")
                .and_then(|t| t.as_str())
                .unwrap_or("http")
                .to_string(),
            endpoint: url.to_string(),
            source,
            raw: raw.clone(),
        }
    } else {
        McpServer {
            name: name.to_string(),
            transport: "unknown".into(),
            endpoint: String::new(),
            source,
            raw: raw.clone(),
        }
    }
}

fn scan_skills(dir: &Path, source: Source, out: &mut Vec<SkillInfo>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let skill_md = e.path().join("SKILL.md");
        if !skill_md.is_file() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&skill_md) else {
            continue;
        };
        let (name, description, body) = parse_frontmatter(&text, &e.file_name().to_string_lossy());
        out.push(SkillInfo {
            name,
            description,
            source,
            path: skill_md,
            body_preview: body.lines().take(40).collect::<Vec<_>>().join("\n"),
        });
    }
}

fn scan_commands(dir: &Path, source: Source, out: &mut Vec<CommandInfo>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (name, description, _) =
            parse_frontmatter(&fs::read_to_string(&p).unwrap_or_default(), &stem);
        out.push(CommandInfo {
            name,
            description,
            source,
            path: Some(p),
        });
    }
}

fn scan_subagents(dir: &Path, source: Source, out: &mut Vec<SubagentInfo>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let stem = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let (name, description, _) =
            parse_frontmatter(&fs::read_to_string(&p).unwrap_or_default(), &stem);
        out.push(SubagentInfo {
            name,
            description,
            source,
            path: p,
        });
    }
}

fn collect_plugins(
    dir: &Path,
    depth: usize,
    seen: &mut BTreeMap<String, PathBuf>,
    out: &mut Vec<PluginInfo>,
) {
    if depth > 3 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let name = e.file_name().to_string_lossy().into_owned();
        // Heuristic: a directory that looks like a plugin contains one of the
        // well-known contribution folders or a plugin manifest.
        let contributes: Vec<String> = ["commands", "skills", "agents", "hooks", ".claude-plugin"]
            .iter()
            .filter(|c| p.join(c).exists())
            .map(|c| c.to_string())
            .collect();
        if !contributes.is_empty() {
            seen.entry(name.clone()).or_insert_with(|| {
                out.push(PluginInfo {
                    name: name.clone(),
                    path: p.clone(),
                    contributes: contributes.clone(),
                });
                p.clone()
            });
        }
        collect_plugins(&p, depth + 1, seen, out);
    }
}

/// Parse simple YAML frontmatter (`---` fenced `key: value` pairs). Lenient:
/// on any surprise we fall back to the fallback name and first paragraph.
fn parse_frontmatter(text: &str, fallback_name: &str) -> (String, String, String) {
    let mut name = fallback_name.to_string();
    let mut description = String::new();
    let body = if let Some(rest) = text.strip_prefix("---") {
        let Some(end) = rest.find("\n---") else {
            return (name, first_paragraph(text), text.to_string());
        };
        let fm = &rest[..end];
        let body = &rest[end + 4..];
        for line in fm.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim().trim_matches('"').trim_matches('\''));
            if k == "name" && !v.is_empty() {
                name = v.to_string();
            } else if k == "description" && !v.is_empty() {
                description = v.to_string();
            }
        }
        body.trim_start_matches('\n').to_string()
    } else {
        text.to_string()
    };
    if description.is_empty() {
        description = first_paragraph(&body);
    }
    (name, description, body)
}

fn first_paragraph(text: &str) -> String {
    text.lines()
        .skip_while(|l| l.trim().is_empty())
        .take_while(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(160)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter() {
        let md = "---\nname: my-skill\ndescription: Does a thing\n---\n\nBody here.";
        let (name, desc, body) = parse_frontmatter(md, "fallback");
        assert_eq!(name, "my-skill");
        assert_eq!(desc, "Does a thing");
        assert!(body.contains("Body here."));
    }

    #[test]
    fn no_frontmatter_falls_back() {
        let (name, desc, _) = parse_frontmatter("Just a body.\nSecond line.", "fb");
        assert_eq!(name, "fb");
        assert!(desc.contains("Just a body."));
    }

    #[test]
    fn mcp_stdio_and_http() {
        let stdio = serde_json::json!({"command": "npx", "args": ["-y", "server"]});
        let m = mcp_from_value("x", &stdio, Source::User);
        assert_eq!(m.transport, "stdio");
        assert!(m.endpoint.contains("npx"));

        let http = serde_json::json!({"url": "https://example.com/mcp", "type": "http"});
        let m = mcp_from_value("y", &http, Source::User);
        assert_eq!(m.transport, "http");
        assert_eq!(m.endpoint, "https://example.com/mcp");
    }

    #[test]
    fn mcp_local_scope_from_state() {
        // `claude mcp add` (scope "local", the default) writes to
        // projects[<dir>].mcpServers in ~/.claude.json — keyed by the
        // plain project path, not the encoded form.
        let state = serde_json::json!({
            "projects": {
                "/home/me/proj": {
                    "mcpServers": {
                        "local-srv": {"type": "stdio", "command": "npx", "args": ["-y", "s"]}
                    }
                },
                "/home/me/other": {"mcpServers": {"elsewhere": {"command": "x"}}}
            }
        });
        let hit = local_mcp(&state, std::path::Path::new("/home/me/proj"));
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].0, "local-srv");
        let m = mcp_from_value(&hit[0].0, &hit[0].1, Source::Local);
        assert_eq!(m.transport, "stdio");
        assert!(m.endpoint.contains("npx"));
        assert_eq!(m.source, Source::Local);
        assert_eq!(m.source.label(), "local");
        // Unknown project → nothing.
        assert!(local_mcp(&state, std::path::Path::new("/nope")).is_empty());
        // Missing sections → nothing, no panic.
        assert!(local_mcp(&serde_json::json!({}), std::path::Path::new("/x")).is_empty());
    }
}
