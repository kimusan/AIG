//! Per-session UI flags (currently: whether the terminal panel is
//! open), keyed by session id, stored at `<user config dir>/aig/flags.json`.
//!
//! Follows the FoldStore pattern: best-effort persistence (atomic
//! write, corrupt/missing file -> empty). Only `true` entries are
//! stored — a flag's default is false, so the file holds nothing but
//! the user's explicit opt-ins.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// session_id -> flag values.
#[derive(Debug, Default, Clone)]
pub struct FlagStore {
    path: Option<PathBuf>,
    data: HashMap<String, bool>,
}

impl FlagStore {
    /// Load from the default location (missing/corrupt file -> empty).
    pub fn load() -> Self {
        Self::load_from(crate::app_config::AppConfig::config_dir().map(|d| d.join("flags.json")))
    }

    /// Load from an explicit path (tests); None keeps everything in memory.
    pub fn load_from(path: Option<PathBuf>) -> Self {
        let Some(path) = path else {
            return Self::default();
        };
        let data = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|v| {
                v.as_object().map(|obj| {
                    obj.iter()
                        .filter_map(|(sid, flag)| Some((sid.clone(), flag.as_bool()?)))
                        .collect()
                })
            })
            .unwrap_or_default();
        Self {
            path: Some(path),
            data,
        }
    }

    /// A session's flag (false when never set — the default).
    pub fn get(&self, session_id: &str) -> bool {
        self.data.get(session_id).copied().unwrap_or(false)
    }

    /// Record a session's flag and save atomically. Safe to call every
    /// frame: an unchanged value (and false on a never-set session)
    /// short-circuits before any write. Best-effort: a write failure
    /// is dropped silently — UI flags are a convenience, never
    /// critical data.
    pub fn set(&mut self, session_id: &str, value: bool) {
        if !value {
            if self.data.remove(session_id).is_none() {
                return; // already at the default, no write
            }
        } else {
            if self.data.get(session_id) == Some(&true) {
                return; // nothing changed, no write
            }
            self.data.insert(session_id.to_string(), true);
        }
        let Some(path) = &self.path else {
            return; // in-memory only
        };
        let _ = save_json(path, &self.data);
    }
}

/// Pretty-printed, atomic write (temp file + rename, with a Windows
/// fallback like the settings writers).
fn save_json(path: &Path, data: &HashMap<String, bool>) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "path has no parent dir".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let json = serde_json::to_string_pretty(data).map_err(|e| format!("serialize: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .or_else(|_| {
            let _ = std::fs::remove_file(path);
            std::fs::rename(&tmp, path)
        })
        .map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "aig-flags-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn roundtrip_and_pruning() {
        let path = scratch("rt").join("flags.json");
        let mut store = FlagStore::load_from(Some(path.clone()));
        assert!(!store.get("s1"), "never set means the default false");

        store.set("s1", true);
        assert!(store.get("s1"));
        // Reload from disk: the flag survived.
        let reloaded = FlagStore::load_from(Some(path.clone()));
        assert!(reloaded.get("s1"), "flag must survive a restart");

        // Clearing removes the entry entirely.
        store.set("s1", false);
        assert!(!store.get("s1"));
        let reloaded = FlagStore::load_from(Some(path.clone()));
        assert!(!reloaded.get("s1"), "cleared entry must not linger on disk");
        assert!(
            !serde_json::to_string(&reloaded.data)
                .unwrap()
                .contains("s1"),
            "pruned from the file too"
        );

        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The every-frame contract: unchanged values and false-on-default
    /// never write.
    #[test]
    fn unchanged_values_never_write() {
        let path = scratch("nowrite").join("flags.json");
        let mut store = FlagStore::load_from(Some(path.clone()));
        store.set("s1", false);
        assert!(!path.exists(), "false on a fresh session: no file");
        store.set("s1", true);
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        store.set("s1", true);
        store.set("s1", true);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            written,
            "unchanged value must not rewrite the file"
        );
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_file_yields_empty_store() {
        let dir = scratch("bad");
        let path = dir.join("flags.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{corrupt").unwrap();
        let store = FlagStore::load_from(Some(path));
        assert!(!store.get("any"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn in_memory_store_never_writes() {
        let mut store = FlagStore::load_from(None);
        store.set("s1", true);
        assert!(store.get("s1"));
        // No path -> no write attempted, no panic.
    }
}
