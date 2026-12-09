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
    /// UI text scale (roadmap 30): 1.0 = 100%. Ctrl+scroll zoom (native)
    /// and the Preferences row / Ctrl+=/-/0 shortcuts all converge here.
    pub zoom: f32,
    /// UI language ("en" / "ko"); default is the system locale.
    pub lang: crate::i18n::Lang,
    /// Opt-in update check on startup (roadmap 31): one plain HTTPS GET
    /// per source (npm registry for the claude CLI, `update_url` for AIG
    /// itself); off by default, and nothing is ever sent anywhere.
    pub check_updates: bool,
    /// Endpoint advertising AIG's own latest release (JSON with a
    /// `version` or GitHub-style `tag_name` field). Empty = AIG check
    /// stays off even when `check_updates` is on.
    pub update_url: String,
    /// Selected custom theme by name (§9, `themes/*.toml`); None = the
    /// builtin `theme`. Falls back to the builtin when the file is gone.
    pub custom_theme: Option<String>,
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
            zoom: 1.0,
            lang: crate::i18n::Lang::detect(),
            check_updates: false,
            update_url: String::new(),
            custom_theme: None,
        }
    }
}

impl AppConfig {
    /// AIG's user config directory (shared by config.json, folds.json, …).
    /// None if no user config dir can be determined (unusual; preferences
    /// then just don't persist).
    ///
    /// Portable mode (roadmap 30): a `portable` marker file next to the
    /// executable keeps everything beside the binary instead — handy for
    /// USB-stick/roaming installs and sandboxes without a writable home.
    pub fn config_dir() -> Option<PathBuf> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|p| p.to_path_buf()));
        Self::config_dir_with_exe(exe_dir.as_deref())
    }

    /// Pure core of [`Self::config_dir`] (tests pass a fake executable
    /// directory): the `portable` marker wins, else the platform user
    /// config dir.
    fn config_dir_with_exe(exe_dir: Option<&Path>) -> Option<PathBuf> {
        if let Some(dir) = exe_dir {
            if dir.join("portable").exists() {
                return Some(dir.to_path_buf());
            }
        }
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
            zoom: v
                .get("zoom")
                .and_then(|z| z.as_f64())
                .map(|z| z as f32)
                .map(|z| z.clamp(0.75, 2.5))
                .unwrap_or(1.0),
            lang: v
                .get("lang")
                .and_then(|l| l.as_str())
                .map(crate::i18n::Lang::from_key)
                .unwrap_or_else(crate::i18n::Lang::detect),
            check_updates: v
                .get("checkUpdates")
                .and_then(|b| b.as_bool())
                .unwrap_or(false),
            update_url: v
                .get("updateUrl")
                .and_then(|s| s.as_str())
                .unwrap_or_default()
                .to_string(),
            custom_theme: v
                .get("customTheme")
                .and_then(|s| s.as_str())
                .map(str::to_string),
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
            "zoom": self.zoom,
            "lang": self.lang.key(),
            "checkUpdates": self.check_updates,
            "updateUrl": self.update_url,
            "customTheme": self.custom_theme,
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

    /// The UI language roundtrips through the config file; an unknown key
    /// or a missing one falls back to English / locale detection instead
    /// of panicking.
    #[test]
    fn lang_roundtrips_and_falls_back() {
        let path = scratch("lang").join("aig/config.json");
        AppConfig {
            lang: crate::i18n::Lang::Ko,
            ..Default::default()
        }
        .save_to(&path)
        .unwrap();
        assert_eq!(AppConfig::load_from(&path).lang, crate::i18n::Lang::Ko);

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, r#"{"lang":"esperanto"}"#).unwrap();
        assert_eq!(
            AppConfig::load_from(&path).lang,
            crate::i18n::Lang::En,
            "unknown lang key = English"
        );
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let path = scratch("rt").join("aig/config.json");
        let cfg = AppConfig {
            theme: ThemePreference::SolarizedLight,
            notify_on_attention: true,
            hidden_message_types: vec!["system".into(), "results".into()],
            close_to_tray: false,
            zoom: 1.25,
            lang: crate::i18n::Lang::Ko,
            check_updates: true,
            update_url: "https://example.invalid/releases/latest".into(),
            custom_theme: Some("my-theme".into()),
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(
            AppConfig::load_from(&path),
            cfg,
            "theme, notification, language and update prefs must survive save+reload"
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

    /// Portable mode (roadmap 30): a `portable` marker file next to the
    /// executable redirects the config dir (config.json, folds.json,
    /// annotations.json all live there); without the marker the platform
    /// user config dir is used.
    #[test]
    fn portable_marker_redirects_config_dir() {
        let dir = scratch("portable");
        std::fs::create_dir_all(&dir).unwrap();

        // No marker: the platform user dir (always Some on supported
        // platforms), never the executable's directory.
        let normal = AppConfig::config_dir_with_exe(Some(&dir)).unwrap();
        assert_ne!(normal, dir, "no marker = user config dir");
        assert!(
            !dir.join("portable").exists() && AppConfig::config_dir_with_exe(None).is_some(),
            "fallback still resolves"
        );

        // With the marker: the executable's directory becomes the config
        // dir — and a roundtrip through it really persists there.
        std::fs::write(dir.join("portable"), b"").unwrap();
        assert_eq!(
            AppConfig::config_dir_with_exe(Some(&dir)),
            Some(dir.clone()),
            "marker = portable dir"
        );
        let cfg_path = dir.join("config.json");
        AppConfig {
            theme: ThemePreference::Nord,
            ..Default::default()
        }
        .save_to(&cfg_path)
        .unwrap();
        assert_eq!(
            AppConfig::load_from(&cfg_path).theme,
            ThemePreference::Nord,
            "portable config roundtrips"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Text scale (roadmap 30) persists, and a hand-edited out-of-range
    /// value clamps on load instead of breaking the layout.
    #[test]
    fn zoom_roundtrips_and_clamps() {
        let path = scratch("zoom").join("aig/config.json");
        AppConfig {
            zoom: 1.4,
            ..Default::default()
        }
        .save_to(&path)
        .unwrap();
        assert!(
            (AppConfig::load_from(&path).zoom - 1.4).abs() < 0.001,
            "zoom must survive save+reload"
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, serde_json::json!({ "zoom": 9.0 }).to_string()).unwrap();
        assert_eq!(
            AppConfig::load_from(&path).zoom,
            2.5,
            "out-of-range zoom clamps to the maximum on load"
        );
        std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap()).unwrap();
    }
}
