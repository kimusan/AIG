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
            small_fast_model: env("ANTHROPIC_SMALL_FAST_MODEL").ok().or_else(|| {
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

/// Find the `claude` executable. Checks PATH first, then common install
/// locations that are often missing from a GUI-launched process's PATH
/// (nvm, local bin, npm).
pub fn find_claude_cli() -> Option<PathBuf> {
    let is_claude = |p: PathBuf| p.is_file().then_some(p);
    let claude_name = if cfg!(windows) {
        "claude.exe"
    } else {
        "claude"
    };

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(found) = is_claude(dir.join(claude_name)) {
                return Some(found);
            }
        }
    }

    let home = directories::UserDirs::new()?.home_dir().to_path_buf();
    let direct = [
        home.join(format!(".local/bin/{claude_name}")),
        // npm global installs (Windows)
        home.join("AppData/Roaming/npm/claude.cmd"),
        home.join(format!(".npm-global/bin/{claude_name}")),
    ];
    direct
        .into_iter()
        .find_map(is_claude)
        .or_else(|| scan_nvm(&home, claude_name))
}

/// Scan nvm version directories (both `~/.nvm/versions/node/*/bin` and
/// `~/.local/share/nvm/*/bin` layouts), newest first.
fn scan_nvm(home: &Path, claude_name: &str) -> Option<PathBuf> {
    let roots = [
        home.join(".nvm/versions/node"),
        home.join(".local/share/nvm"),
    ];
    let mut versions: Vec<PathBuf> = Vec::new();
    for root in roots {
        if let Ok(entries) = fs::read_dir(&root) {
            versions.extend(entries.flatten().map(|e| e.path()));
        }
    }
    versions.sort_by(|a, b| b.file_name().cmp(&a.file_name()));
    for v in versions {
        // Both layouts put the binary in `bin/`.
        if let Some(found) = v
            .join("bin")
            .join(claude_name)
            .is_file()
            .then_some(v.join("bin").join(claude_name))
        {
            return Some(found);
        }
    }
    None
}

/// One prompt-history entry from `~/.claude.json` (per-project `history`
/// array, as maintained by the CLI for its own up-arrow recall).
#[derive(Debug, Clone, PartialEq)]
pub struct PromptHistoryEntry {
    pub display: String,
    pub timestamp: Option<u64>,
}

/// Prompt history for a project: the `projects[<path>].history` array from
/// `~/.claude.json`, oldest first, leniently parsed (missing file, missing
/// project or unexpected shapes yield an empty list, never an error).
pub fn prompt_history(paths: &ClaudePaths, project: Option<&Path>) -> Vec<PromptHistoryEntry> {
    let Some(state) = read_json(&paths.state_file) else {
        return Vec::new();
    };
    let Some(project) = project else {
        return Vec::new();
    };
    let key = project.to_string_lossy().to_string();
    let entries = state
        .get("projects")
        .and_then(|p| p.get(&key))
        .and_then(|p| p.get("history"))
        .and_then(|h| h.as_array());
    let Some(entries) = entries else {
        return Vec::new();
    };
    let mut out: Vec<PromptHistoryEntry> = entries
        .iter()
        .filter_map(|e| {
            let display = e.get("display").and_then(|d| d.as_str())?;
            let display = display.trim();
            if display.is_empty() {
                return None;
            }
            Some(PromptHistoryEntry {
                display: display.to_string(),
                timestamp: e.get("timestamp").and_then(|t| t.as_u64()),
            })
        })
        .collect();
    // The array isn't guaranteed sorted by timestamp; a stable sort keeps
    // file order for equal/absent timestamps and orders the rest.
    out.sort_by_key(|e| e.timestamp);
    out
}

/// Write the user settings file with validation and a backup.
///
/// - `json` must parse as a JSON object (top-level `{...}`).
/// - The previous file, if any, is preserved as `settings.json.bak`.
/// - The new content is written to a temp file and renamed over the target
///   so a crash mid-write can't leave a truncated settings file.
pub fn write_user_settings(paths: &ClaudePaths, json: &str) -> Result<(), String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    if !value.is_object() {
        return Err("settings must be a JSON object".to_string());
    }

    let target = paths.user_settings();
    let parent = target
        .parent()
        .ok_or_else(|| "settings path has no parent dir".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;

    // Backup the previous version before overwriting.
    if let Ok(previous) = std::fs::read_to_string(&target) {
        let bak = target.with_extension("json.bak");
        std::fs::write(&bak, previous)
            .map_err(|e| format!("cannot write backup {}: {e}", bak.display()))?;
    }

    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &target)
        .or_else(|_| {
            // Windows: rename over an existing file fails; fall back to a
            // plain replace (the backup already protects the old content).
            std::fs::remove_file(&target)?;
            std::fs::rename(&tmp, &target)
        })
        .map_err(|e| format!("cannot replace {}: {e}", target.display()))?;
    Ok(())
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

    #[test]
    fn nvm_scan_finds_claude() {
        let tmp = std::env::temp_dir().join(format!(
            "aig-nvm-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin = tmp.join(".local/share/nvm/v27.0.0/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("claude"), "#!/bin/sh\n").unwrap();
        assert_eq!(scan_nvm(&tmp, "claude"), Some(bin.join("claude")));
        fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn write_user_settings_validates_and_backs_up() {
        let home = std::env::temp_dir().join(format!(
            "aig-settings-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(home.join(".claude")).unwrap();
        let paths = ClaudePaths::with_home(&home);

        // Invalid JSON and non-object roots are rejected without touching disk.
        assert!(write_user_settings(&paths, "{oops").is_err());
        assert!(write_user_settings(&paths, "[1,2]").is_err());
        assert!(!paths.user_settings().exists());

        // First write creates the file.
        write_user_settings(&paths, r#"{"model":"m1"}"#).unwrap();
        assert_eq!(
            fs::read_to_string(paths.user_settings()).unwrap(),
            r#"{"model":"m1"}"#
        );

        // Second write backs up the first version.
        write_user_settings(&paths, r#"{"model":"m2"}"#).unwrap();
        assert_eq!(
            fs::read_to_string(paths.user_settings()).unwrap(),
            r#"{"model":"m2"}"#
        );
        assert_eq!(
            fs::read_to_string(paths.user_settings().with_extension("json.bak")).unwrap(),
            r#"{"model":"m1"}"#
        );

        fs::remove_dir_all(&home).unwrap();
    }
}

#[cfg(test)]
mod prompt_history_tests {
    use super::*;

    fn home_with_history() -> std::path::PathBuf {
        let home = std::env::temp_dir().join(format!(
            "aig-hist-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&home).unwrap();
        fs::write(
            home.join(".claude.json"),
            concat!(
                r#"{"projects":{"/home/u/proj":{"history":["#,
                r#"{"display":"first prompt","timestamp":100},"#,
                r#"{"display":"  ","timestamp":200},"#,
                r#"{"display":"later prompt","timestamp":300},"#,
                r#"{"timestamp":400},"#,
                r#"{"display":"shuffled early","timestamp":50}"#,
                r#"]},"/other":{}}}"#
            ),
        )
        .unwrap();
        home
    }

    #[test]
    fn parses_sorted_and_filtered() {
        let home = home_with_history();
        let paths = ClaudePaths::with_home(&home);
        let entries = prompt_history(&paths, Some(Path::new("/home/u/proj")));
        assert_eq!(
            entries,
            vec![
                PromptHistoryEntry {
                    display: "shuffled early".into(),
                    timestamp: Some(50)
                },
                PromptHistoryEntry {
                    display: "first prompt".into(),
                    timestamp: Some(100)
                },
                PromptHistoryEntry {
                    display: "later prompt".into(),
                    timestamp: Some(300)
                },
            ],
            "blank and display-less entries dropped, sorted by timestamp"
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn missing_file_project_or_none_are_empty() {
        let home = home_with_history();
        let paths = ClaudePaths::with_home(&home);
        assert!(prompt_history(&paths, None).is_empty());
        assert!(prompt_history(&paths, Some(Path::new("/nope"))).is_empty());
        let bare = std::env::temp_dir().join(format!(
            "aig-hist-bare-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&bare).unwrap();
        let paths = ClaudePaths::with_home(&bare);
        assert!(prompt_history(&paths, Some(Path::new("/home/u/proj"))).is_empty());
        fs::remove_dir_all(&bare).unwrap();
        fs::remove_dir_all(&home).ok();
    }
}
