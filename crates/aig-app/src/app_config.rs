//! AIG's own tiny config file (not claude-cli's): persists GUI preferences
//! like the selected theme across restarts.
//!
//! Stored at `<user config dir>/aig/config.json` (`~/.config/aig` on Linux,
//! `%APPDATA%\aig` on Windows). Lenient: a missing or corrupt file yields
//! defaults, and writes are atomic (temp file + rename).

use std::path::{Path, PathBuf};

use aig_render::ThemePreference;

#[derive(Debug, Clone, PartialEq)]
pub struct AppConfig {
    pub theme: ThemePreference,
    /// OS desktop notifications on attention (turn finished, watched
    /// session grew) while the window is unfocused. Opt-in.
    pub notify_on_attention: bool,
    /// Message categories hidden from transcripts ("system", "thinking",
    /// "results", "commands"); empty = show everything.
    pub hidden_message_types: Vec<String>,
    /// Closing the window hides it to the tray instead of quitting while
    /// the tray backend is available (roadmap 26). Quit then lives in
    /// the tray menu.
    pub close_to_tray: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemePreference::default(),
            notify_on_attention: false,
            hidden_message_types: Vec::new(),
            // Opt-out: with a working tray, hiding is the expected
            // "keep my sessions running" behavior.
            close_to_tray: true,
        }
    }
}

impl AppConfig {
    /// AIG's user config directory (shared by config.json, folds.json, …).
    /// None if no user config dir can be determined (unusual; preferences
    /// then just don't persist).
    pub fn config_dir() -> Option<PathBuf> {
        directories::ProjectDirs::from("", "", "aig").map(|d| d.config_dir().to_path_buf())
    }

    /// Where the config file lives.
    pub fn path() -> Option<PathBuf> {
        Self::config_dir().map(|d| d.join("config.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    /// Best-effort save: create the directory, write via temp file + rename.
    /// Errors are returned but the caller may ignore them (config is not
    /// critical data).
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no user config dir")?;
        self.save_to(&path)
    }

    fn load_from(path: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Self::default();
        };
        Self {
            theme: v
                .get("theme")
                .and_then(|t| t.as_str())
                .map(ThemePreference::from_key)
                .unwrap_or_default(),
            notify_on_attention: v
                .get("notifyOnAttention")
                .and_then(|b| b.as_bool())
                .unwrap_or(false),
            hidden_message_types: v
                .get("hideMessageTypes")
                .and_then(|t| t.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|k| k.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            close_to_tray: v
                .get("closeToTray")
                .and_then(|b| b.as_bool())
                .unwrap_or(true),
        }
    }

    fn save_to(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or_else(|| "config path has no parent".to_string())?;
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        let json = serde_json::json!({
            "theme": self.theme.key(),
            "notifyOnAttention": self.notify_on_attention,
            "hideMessageTypes": self.hidden_message_types,
            "closeToTray": self.close_to_tray,
        })
        .to_string();
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path)
            .or_else(|_| {
                // Windows: rename over an existing file fails; plain replace.
                let _ = std::fs::remove_file(path);
                std::fs::rename(&tmp, path)
            })
            .map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "aig-appcfg-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn theme_keys_roundtrip() {
        for pref in aig_render::BUILTIN_THEMES {
            assert_eq!(ThemePreference::from_key(pref.key()), *pref);
        }
        assert_eq!(ThemePreference::from_key("nope"), ThemePreference::Dark);
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let path = scratch("rt").join("aig/config.json");
        let cfg = AppConfig {
            theme: ThemePreference::SolarizedLight,
            notify_on_attention: true,
            hidden_message_types: vec!["system".into(), "results".into()],
            close_to_tray: false,
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(
            AppConfig::load_from(&path),
            cfg,
            "theme and notification pref must survive save+reload"
        );
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn older_config_without_new_keys_defaults_empty() {
        let path = scratch("old").join("aig/config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            serde_json::json!({ "theme": "solarized-light", "notifyOnAttention": true })
                .to_string(),
        )
        .unwrap();
        let cfg = AppConfig::load_from(&path);
        assert_eq!(cfg.theme, ThemePreference::SolarizedLight);
        assert!(cfg.notify_on_attention);
        assert!(
            cfg.hidden_message_types.is_empty(),
            "missing key = everything visible"
        );
        assert!(
            cfg.close_to_tray,
            "missing key = close-to-tray enabled by default"
        );
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_config_falls_back_to_default() {
        let path = scratch("bad").join("aig/config.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{corrupt json").unwrap();
        assert_eq!(AppConfig::load_from(&path), AppConfig::default());
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
}
