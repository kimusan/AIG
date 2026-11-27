//! Per-session fold-state persistence: which collapsible blocks (tool
//! runs, thinking, results) the user opened, keyed by session id, stored
//! at `<user config dir>/aig/folds.json`.
//!
//! Collapsibles default to folded (claude-cli convention), so only the
//! opened exceptions are stored — usually a handful of ids per session.
//! Fold ids (`"{entry_uuid}:{block_index}"`, meta-note ids) are stable
//! across reloads because they derive from transcript entry uuids.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// session_id -> fold ids the user opened.
#[derive(Debug, Default, Clone)]
pub struct FoldStore {
    path: Option<PathBuf>,
    data: HashMap<String, Vec<String>>,
}

impl FoldStore {
    /// Load from the default location (missing/corrupt file -> empty).
    pub fn load() -> Self {
        Self::load_from(crate::app_config::AppConfig::config_dir().map(|d| d.join("folds.json")))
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
                        .filter_map(|(sid, ids)| {
                            let ids: Vec<String> = ids
                                .as_array()?
                                .iter()
                                .filter_map(|i| i.as_str().map(str::to_string))
                                .collect();
                            Some((sid.clone(), ids))
                        })
                        .collect()
                })
            })
            .unwrap_or_default();
        Self {
            path: Some(path),
            data,
        }
    }

    /// The opened fold ids recorded for a session.
    pub fn get(&self, session_id: &str) -> HashSet<String> {
        self.data
            .get(session_id)
            .map(|ids| ids.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Record a session's opened fold ids (empty removes the entry) and
    /// save atomically. Best-effort: a write failure is dropped silently —
    /// fold state is a convenience, never critical data.
    pub fn set(&mut self, session_id: &str, opened: &HashSet<String>) {
        let mut ids: Vec<String> = opened.iter().cloned().collect();
        ids.sort();
        if ids.is_empty() {
            if self.data.remove(session_id).is_none() {
                return; // nothing changed, no write
            }
        } else {
            if self.data.get(session_id) == Some(&ids) {
                return; // nothing changed, no write
            }
            self.data.insert(session_id.to_string(), ids);
        }
        let Some(path) = &self.path else {
            return; // in-memory only
        };
        // Best-effort save (like AppConfig): fold state is a convenience,
        // never critical data.
        let _ = save_json(path, &self.data);
    }
}

/// Pretty-printed, atomic write (temp file + rename, with a Windows
/// fallback like the settings writers).
fn save_json(path: &Path, data: &HashMap<String, Vec<String>>) -> Result<(), String> {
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
            "aig-folds-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn roundtrip_and_pruning() {
        let path = scratch("rt").join("folds.json");
        let mut store = FoldStore::load_from(Some(path.clone()));
        assert!(store.get("s1").is_empty());

        let mut ids: HashSet<String> = ["a1:0".into(), "a1:2".into()].into();
        store.set("s1", &ids);
        assert_eq!(store.get("s1"), ids);

        // Reload from disk: the state survived.
        let reloaded = FoldStore::load_from(Some(path.clone()));
        assert_eq!(reloaded.get("s1"), ids);

        // Overwrite, then clear: empty removes the entry entirely.
        ids.insert("u9:0".into());
        store.set("s1", &ids);
        assert_eq!(store.get("s1").len(), 3);
        store.set("s1", &HashSet::new());
        assert!(store.get("s1").is_empty());
        let reloaded = FoldStore::load_from(Some(path.clone()));
        assert!(
            reloaded.get("s1").is_empty(),
            "cleared entry must not linger on disk"
        );
        assert!(
            !serde_json::to_string(&reloaded.data)
                .unwrap()
                .contains("s1"),
            "pruned from the file too"
        );

        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn corrupt_file_yields_empty_store() {
        let dir = scratch("bad");
        let path = dir.join("folds.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{corrupt").unwrap();
        let store = FoldStore::load_from(Some(path));
        assert!(store.get("any").is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn in_memory_store_never_writes() {
        let mut store = FoldStore::load_from(None);
        let ids: HashSet<String> = ["x".into()].into();
        store.set("s1", &ids);
        assert_eq!(store.get("s1"), ids);
        // No path -> no write attempted, no panic.
    }
}
