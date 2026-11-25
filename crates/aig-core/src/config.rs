//! Configuration reading and model resolution.
//!
//! Reads (never writes) claude-cli's config files:
//! - `~/.claude/settings.json` (user settings)
//! - `<project>/.claude/settings.json` + `settings.local.json` (project)
//! - `~/.claude.json` (global state: mcpServers, per-project history)
//!
//! Model resolution mirrors the CLI's precedence as far as it is observable
//! from outside: env vars, then user settings, then the CLI default. The
//! *effective* model for a live session is reported by the stream-json init
//! message (see aig-ipc) — that always wins for display.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::paths::ClaudePaths;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelSource {
    EnvAnthropicModel,
    EnvBedrock,
    EnvVertex,
    UserSettings,
    ProjectSettings,
    Default,
}

impl ModelSource {
    pub fn label(&self) -> &'static str {
        match self {
            ModelSource::EnvAnthropicModel => "env: ANTHROPIC_MODEL",
            ModelSource::EnvBedrock => "env: CLAUDE_CODE_USE_BEDROCK",
            ModelSource::EnvVertex => "env: CLAUDE_CODE_USE_VERTEX",
            ModelSource::UserSettings => "~/.claude/settings.json",
            ModelSource::ProjectSettings => "project settings",
            ModelSource::Default => "claude-cli default",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelInfo {
    pub id: String,
    pub source: ModelSource,
    /// Custom OpenAI-compatible endpoint, if configured.
    pub base_url: Option<String>,
    pub has_auth_token: bool,
    pub small_fast_model: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ConfigSnapshot {
    /// Raw merged settings (user + project + local), user-deep.
    pub settings: Value,
    /// Raw `~/.claude.json` state (projects, mcpServers, history).
    pub state: Value,
    /// Resolved model at user/project scope.
    pub model: Option<ModelInfo>,
    /// MCP servers found in global state (name -> raw config).
    pub global_mcp: BTreeMap<String, Value>,
    /// Per-project prompt history from state (project path -> list).
    pub history: BTreeMap<String, Vec<String>>,
}

impl ConfigSnapshot {
    /// Read all config sources for an optional current project directory.
    pub fn load(paths: &ClaudePaths, project_dir: Option<&Path>) -> Self {
        let user_settings = read_json(paths.user_settings()).unwrap_or(Value::Null);
        let (proj_settings, proj_local) = match project_dir {
            Some(dir) => {
                let s = read_json(dir.join(".claude/settings.json")).unwrap_or(Value::Null);
                let l = read_json(dir.join(".claude/settings.local.json")).unwrap_or(Value::Null);
                (s, l)
            }
            None => (Value::Null, Value::Null),
        };
        let state = read_json(&paths.state_file).unwrap_or(Value::Null);

        let settings = deep_merge(
            user_settings,
            deep_merge(proj_settings.clone(), proj_local.clone()),
        );

        // --- model resolution (observable precedence) ---
        let env = std::env::var;
        let mut model = None;
        let mut source = ModelSource::Default;
        let mut id = String::new();
        if let Ok(m) = env("ANTHROPIC_MODEL") {
            id = m;
            source = ModelSource::EnvAnthropicModel;
            model = Some(());
        } else if env("CLAUDE_CODE_USE_BEDROCK").is_ok_and(|v| v == "1" || v == "true") {
            id = env("ANTHROPIC_BEDROCK_MODEL").unwrap_or_else(|_| "bedrock-default".into());
            source = ModelSource::EnvBedrock;
            model = Some(());
        } else if env("CLAUDE_CODE_USE_VERTEX").is_ok_and(|v| v == "1" || v == "true") {
            id = env("ANTHROPIC_VERTEX_MODEL").unwrap_or_else(|_| "vertex-default".into());
            source = ModelSource::EnvVertex;
            model = Some(());
        } else if let Some(m) = settings.get("model").and_then(|v| v.as_str()) {
            id = m.to_string();
            source = if proj_settings.get("model").is_some() || proj_local.get("model").is_some() {
                ModelSource::ProjectSettings
            } else {
                ModelSource::UserSettings
            };
            model = Some(());
        }
        let model = model.map(|_| ModelInfo {
            id,
            source,
            base_url: env("ANTHROPIC_BASE_URL").ok(),
            has_auth_token: env("ANTHROPIC_AUTH_TOKEN").is_ok() || env("ANTHROPIC_API_KEY").is_ok(),
            small_fast_model: env("ANTHROPIC_SMALL_FAST_MODEL")
                .ok()
                .or_else(|| {
                    settings
                        .get("ANTHROPIC_SMALL_FAST_MODEL")
                        .and_then(|v| v.as_str())
                        .map(String::from)
                }),
        });

        // --- MCP servers from global state ---
        let mut global_mcp = BTreeMap::new();
        if let Some(map) = state.get("mcpServers").and_then(|v| v.as_object()) {
            for (k, v) in map {
                global_mcp.insert(k.clone(), v.clone());
            }
        }

        // --- per-project history from state ---
        let mut history = BTreeMap::new();
        if let Some(projects) = state.get("projects").and_then(|v| v.as_object()) {
            for (encoded, v) in projects {
                if let Some(arr) = v.get("history").and_then(|h| h.as_array()) {
                    let items: Vec<String> = arr
                        .iter()
                        .filter_map(|h| h.get("display").and_then(|d| d.as_str()).map(String::from))
                        .collect();
                    if !items.is_empty() {
                        history.insert(encoded.clone(), items);
                    }
                }
            }
        }

        ConfigSnapshot {
            settings,
            state,
            model,
            global_mcp,
            history,
        }
    }
}

fn read_json(path: impl AsRef<Path>) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Deep-merge `over` on top of `base` (objects merged recursively, everything
/// else replaced). Nulls are treated as absent.
pub fn deep_merge(base: Value, over: Value) -> Value {
    match (base, over) {
        (Value::Object(a), Value::Object(b)) => {
            let mut out = a;
            for (k, v) in b {
                let merged = match out.remove(&k) {
                    Some(existing) => deep_merge(existing, v),
                    None => v,
                };
                out.insert(k, merged);
            }
            Value::Object(out)
        }
        (Value::Null, over) => over,
        (base, Value::Null) => base,
        (_, over) => over,
    }
}

/// Find the `claude` executable on PATH (plus a few common fallbacks).
pub fn find_claude_cli() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(if cfg!(windows) { "claude.exe" } else { "claude" });
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    // Common non-PATH install locations.
    let home = directories::UserDirs::new()?.home_dir().to_path_buf();
    let fallbacks = [
        home.join(".local/bin/claude"),
        home.join(".local/bin/claude.exe"),
        home.join("AppData/Roaming/npm/claude.cmd"),
    ];
    fallbacks.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_merge_prefers_over() {
        let base = serde_json::json!({"a": 1, "nested": {"x": 1, "y": 2}});
        let over = serde_json::json!({"nested": {"y": 9, "z": 3}, "b": 2});
        let out = deep_merge(base, over);
        assert_eq!(out["a"], 1);
        assert_eq!(out["b"], 2);
        assert_eq!(out["nested"]["x"], 1);
        assert_eq!(out["nested"]["y"], 9);
        assert_eq!(out["nested"]["z"], 3);
    }

    #[test]
    fn null_over_keeps_base() {
        let base = serde_json::json!({"a": 1});
        let over = serde_json::json!({"a": null});
        assert_eq!(deep_merge(base, over)["a"], 1);
    }
}
