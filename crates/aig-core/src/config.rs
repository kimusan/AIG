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
    /// Dot-joined key path → scopes that define it, in precedence
    /// order (project-local, project, user): the first entry is the
    /// effective source, the rest are overridden.
    pub settings_sources: BTreeMap<String, Vec<SettingsScope>>,
    /// Raw `~/.claude.json` state (projects, mcpServers, history).
    pub state: Value,
    /// Resolved model at user/project scope.
    pub model: Option<ModelInfo>,
    /// MCP servers found in global state (name -> raw config).
    pub global_mcp: BTreeMap<String, Value>,
    /// Per-project prompt history from state (project path -> list).
    pub history: BTreeMap<String, Vec<String>>,
}

/// Which settings file a key came from. Order is precedence: later
/// scopes in [`ConfigSnapshot::settings_sources`] are overridden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingsScope {
    /// `.claude/settings.local.json` in the project.
    Local,
    /// `.claude/settings.json` in the project.
    Project,
    /// `~/.claude/settings.json`.
    User,
}

/// Flatten a JSON object into dot-joined key paths (`permissions.allow`),
/// recursing into nested objects (arrays are leaves).
fn flatten_paths(v: &Value, prefix: &str, out: &mut Vec<String>) {
    let Some(obj) = v.as_object() else { return };
    for (k, val) in obj {
        let path = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        out.push(path.clone());
        if val.is_object() {
            flatten_paths(val, &path, out);
        }
    }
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

        // --- settings provenance (§8): which file defines each key ---
        // Scopes are inserted in precedence order, so each entry lists
        // the effective source first and the overridden ones after.
        // Computed before the merge consumes the source values.
        let mut settings_sources: BTreeMap<String, Vec<SettingsScope>> = BTreeMap::new();
        for (v, scope) in [
            (&proj_local, SettingsScope::Local),
            (&proj_settings, SettingsScope::Project),
            (&user_settings, SettingsScope::User),
        ] {
            let mut paths = Vec::new();
            flatten_paths(v, "", &mut paths);
            for p in paths {
                settings_sources.entry(p).or_default().push(scope);
            }
        }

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
            settings_sources,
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
    write_settings_file(&paths.user_settings(), json)
}

/// Write a project's `.claude/settings.local.json` (permission rules,
/// local-only overrides). Same validation, backup and atomic rename as
/// [`write_user_settings`]; the `.claude` directory is created if missing.
pub fn write_project_local_settings(project_dir: &Path, json: &str) -> Result<(), String> {
    write_settings_file(
        &project_dir.join(".claude").join("settings.local.json"),
        json,
    )
}

/// Shared settings writer: `json` must parse as a JSON object; the previous
/// file is preserved as `<name>.bak`; the write goes through a temp file and
/// rename so a crash mid-write can't leave a truncated settings file.
fn write_settings_file(target: &Path, json: &str) -> Result<(), String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    if !value.is_object() {
        return Err("settings must be a JSON object".to_string());
    }

    let parent = target
        .parent()
        .ok_or_else(|| "settings path has no parent dir".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;

    // Backup the previous version before overwriting.
    if let Ok(previous) = std::fs::read_to_string(target) {
        let bak = target.with_extension("json.bak");
        std::fs::write(&bak, previous)
            .map_err(|e| format!("cannot write backup {}: {e}", bak.display()))?;
    }

    let tmp = target.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, target)
        .or_else(|_| {
            // Windows: rename over an existing file fails; fall back to a
            // plain replace (the backup already protects the old content).
            std::fs::remove_file(target)?;
            std::fs::rename(&tmp, target)
        })
        .map_err(|e| format!("cannot replace {}: {e}", target.display()))?;
    Ok(())
}

/// Permission rules from a settings object: `permissions.allow` / `deny` /
/// `ask` string arrays (missing or malformed pieces come back empty).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PermissionRules {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub ask: Vec<String>,
}

impl PermissionRules {
    pub fn from_settings(settings: &serde_json::Value) -> Self {
        let list = |key: &str| -> Vec<String> {
            settings
                .get("permissions")
                .and_then(|p| p.get(key))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|r| r.as_str())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        Self {
            allow: list("allow"),
            deny: list("deny"),
            ask: list("ask"),
        }
    }

    /// Write the three lists back into a settings object, replacing only
    /// the `allow`/`deny`/`ask` keys. Other keys in `permissions`
    /// (`defaultMode`, `additionalDirectories`, …) and every other
    /// settings key are preserved; empty lists remove their key.
    pub fn apply_to(&self, settings: &mut serde_json::Value) {
        let Some(obj) = settings.as_object_mut() else {
            return;
        };
        let lists = [
            ("allow", &self.allow),
            ("deny", &self.deny),
            ("ask", &self.ask),
        ];
        let perms = if lists.iter().any(|(_, r)| !r.is_empty()) {
            let perms = obj
                .entry("permissions")
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            if !perms.is_object() {
                *perms = serde_json::Value::Object(serde_json::Map::new());
            }
            perms.as_object_mut().unwrap()
        } else {
            match obj.get_mut("permissions") {
                Some(p) if p.is_object() => p.as_object_mut().unwrap(),
                _ => return,
            }
        };
        for (key, rules) in lists {
            if rules.is_empty() {
                perms.remove(key);
            } else {
                perms.insert(
                    key.to_string(),
                    serde_json::Value::Array(
                        rules
                            .iter()
                            .map(|r| serde_json::Value::String(r.clone()))
                            .collect(),
                    ),
                );
            }
        }
    }
}

/// A syntactically valid permission rule: `Tool`, `Tool(spec)` or a bare
/// spec-less token — e.g. `Bash`, `Bash(npm run test:*)`, `Read(~/.zshrc)`,
/// `mcp__github__*`. Tool names are alphanumeric/underscore/`*`; specs may
/// contain almost anything but must not be empty or contain newlines.
pub fn valid_permission_rule(rule: &str) -> bool {
    let rule = rule.trim();
    if rule.is_empty() || rule.contains('\n') || rule.contains('\r') {
        return false;
    }
    let token = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '*')
    };
    match (rule.find('('), rule.rfind(')')) {
        (Some(open), Some(close)) => {
            open > 0
                && open < close
                && close == rule.len() - 1
                && token(&rule[..open])
                && !rule[open + 1..close].trim().is_empty()
        }
        (None, None) => token(rule),
        _ => false,
    }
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

    /// Settings provenance (§8): each key maps to the files defining
    /// it, effective source first; nested keys flatten to dot paths;
    /// keys absent from all files don't appear at all.
    #[test]
    fn settings_sources_track_precedence() {
        let tmp = std::env::temp_dir().join(format!(
            "aig-prov-test-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let paths = ClaudePaths::with_home(&tmp);
        std::fs::create_dir_all(paths.user_settings().parent().unwrap()).unwrap();
        std::fs::write(
            paths.user_settings(),
            r#"{"model": "sonnet", "permissions": {"allow": ["Bash"], "deny": []}, "onlyUser": true}"#,
        )
        .unwrap();
        let proj = tmp.join("proj");
        std::fs::create_dir_all(proj.join(".claude")).unwrap();
        std::fs::write(
            proj.join(".claude/settings.json"),
            r#"{"model": "opus", "permissions": {"allow": ["Read"]}}"#,
        )
        .unwrap();
        std::fs::write(
            proj.join(".claude/settings.local.json"),
            r#"{"onlyLocal": 1}"#,
        )
        .unwrap();

        let snap = ConfigSnapshot::load(&paths, Some(&proj));
        let s = &snap.settings_sources;
        // Overridden key: project wins, user follows.
        assert_eq!(
            s.get("model"),
            Some(&vec![SettingsScope::Project, SettingsScope::User])
        );
        // Nested paths flatten; per-scope lists reflect who defines what.
        assert_eq!(
            s.get("permissions.allow"),
            Some(&vec![SettingsScope::Project, SettingsScope::User])
        );
        assert_eq!(s.get("permissions.deny"), Some(&vec![SettingsScope::User]));
        assert_eq!(s.get("onlyLocal"), Some(&vec![SettingsScope::Local]));
        assert_eq!(s.get("onlyUser"), Some(&vec![SettingsScope::User]));
        assert!(!s.contains_key("nope"), "absent keys don't appear");

        // Without a project dir, only the user file contributes.
        let snap = ConfigSnapshot::load(&paths, None);
        assert_eq!(
            snap.settings_sources.get("model"),
            Some(&vec![SettingsScope::User])
        );

        std::fs::remove_dir_all(&tmp).ok();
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

#[cfg(test)]
mod permission_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rules_roundtrip_settings() {
        let settings = json!({
            "model": "sonnet",
            "permissions": {
                "defaultMode": "acceptEdits",
                "allow": ["Bash", "Read(~/.zshrc)"],
                "deny": ["Bash(rm:*)"],
                "additionalDirectories": ["../shared"]
            }
        });
        let rules = PermissionRules::from_settings(&settings);
        assert_eq!(rules.allow, vec!["Bash", "Read(~/.zshrc)"]);
        assert_eq!(rules.deny, vec!["Bash(rm:*)"]);
        assert!(rules.ask.is_empty());

        // Apply into an object that already has other permissions keys:
        // only the three rule lists change, everything else survives.
        let mut out =
            json!({"model": "opus", "permissions": {"defaultMode": "plan", "ask": ["WebFetch"]}});
        rules.apply_to(&mut out);
        assert_eq!(out["model"], "opus");
        assert_eq!(out["permissions"]["defaultMode"], "plan");
        assert_eq!(
            out["permissions"]["allow"],
            settings["permissions"]["allow"]
        );
        assert_eq!(out["permissions"]["deny"], settings["permissions"]["deny"]);
        assert!(
            out["permissions"].get("ask").is_none(),
            "empty list removes its key"
        );

        // Clearing every list removes the three keys but keeps the rest.
        let mut cleared = out.clone();
        PermissionRules::default().apply_to(&mut cleared);
        assert!(cleared["permissions"].get("allow").is_none());
        assert!(cleared["permissions"].get("deny").is_none());
        assert_eq!(cleared["permissions"]["defaultMode"], "plan");

        // Missing permissions -> empty rules; apply with nothing -> no key.
        let mut bare = json!({});
        assert!(PermissionRules::from_settings(&bare) == PermissionRules::default());
        PermissionRules::default().apply_to(&mut bare);
        assert!(bare.get("permissions").is_none());
    }

    #[test]
    fn rule_validation() {
        for ok in [
            "Bash",
            "Bash(npm run test:*)",
            "Read(~/.zshrc)",
            "WebFetch(domain:example.com)",
            "mcp__github__create_issue",
            "mcp__github__*",
        ] {
            assert!(valid_permission_rule(ok), "{ok} should be valid");
        }
        for bad in [
            "",
            "   ",
            "Bash(",
            "Bash)",
            "(no-tool)",
            "with space",
            "a\nb",
        ] {
            assert!(!valid_permission_rule(bad), "{bad:?} should be invalid");
        }
    }

    #[test]
    fn project_local_writer_preserves_and_backs_up() {
        let dir = std::env::temp_dir().join(format!(
            "aig-perm-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(write_project_local_settings(&dir, "not json").is_err());
        assert!(write_project_local_settings(&dir, "[1,2]").is_err());

        write_project_local_settings(&dir, r#"{"model":"sonnet"}"#).unwrap();
        let target = dir.join(".claude/settings.local.json");
        assert_eq!(
            fs::read_to_string(&target).unwrap(),
            r#"{"model":"sonnet"}"#
        );

        write_project_local_settings(&dir, r#"{"model":"opus"}"#).unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), r#"{"model":"opus"}"#);
        // Previous version preserved as .bak.
        assert_eq!(
            fs::read_to_string(dir.join(".claude/settings.local.json.bak")).unwrap(),
            r#"{"model":"sonnet"}"#
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
