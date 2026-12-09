//! Per-session annotations: bookmarked messages and free-form notes,
//! keyed by session id, stored at `<user config dir>/aig/annotations.json`.
//!
//! Follows the FoldStore pattern: best-effort persistence (atomic write,
//! corrupt/missing file -> empty), empty entries are pruned so the file
//! only holds sessions the user actually annotated.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Bookmarked entry uuids + notes for one session.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Annotations {
    pub bookmarks: Vec<String>,
    pub notes: String,
}

/// session_id -> annotations.
#[derive(Debug, Default, Clone)]
pub struct AnnotationStore {
    path: Option<PathBuf>,
    data: HashMap<String, Annotations>,
}

impl AnnotationStore {
    /// Load from the default location (missing/corrupt file -> empty).
    pub fn load() -> Self {
        Self::load_from(
            crate::app_config::AppConfig::config_dir().map(|d| d.join("annotations.json")),
        )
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
                        .filter_map(|(sid, a)| {
                            let a = a.as_object()?;
                            let bookmarks = a
                                .get("bookmarks")?
                                .as_array()?
                                .iter()
                                .filter_map(|b| b.as_str().map(str::to_string))
                                .collect();
                            let notes = a
                                .get("notes")
                                .and_then(|n| n.as_str())
                                .unwrap_or_default()
                                .to_string();
                            Some((sid.clone(), Annotations { bookmarks, notes }))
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

    /// The annotations recorded for a session (empty if none).
    pub fn get(&self, session_id: &str) -> Annotations {
        self.data.get(session_id).cloned().unwrap_or_default()
    }

    /// Record a session's annotations (empty removes the entry) and save
    /// atomically. Best-effort: a write failure is dropped silently —
    /// annotations are a convenience, never critical data.
    pub fn set(&mut self, session_id: &str, annotations: &Annotations) {
        if annotations.bookmarks.is_empty() && annotations.notes.is_empty() {
            if self.data.remove(session_id).is_none() {
                return; // nothing changed, no write
            }
        } else {
            if self.data.get(session_id) == Some(annotations) {
                return; // nothing changed, no write
            }
            self.data
                .insert(session_id.to_string(), annotations.clone());
        }
        let Some(path) = &self.path else {
            return; // in-memory only
        };
        let _ = save_json(path, &self.data);
    }
}

/// Pretty-printed, atomic write (temp file + rename, with a Windows
/// fallback like the settings writers). Serialized by hand to mirror the
/// hand-rolled loader.
fn save_json(path: &Path, data: &HashMap<String, Annotations>) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "path has no parent dir".to_string())?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let obj: serde_json::Map<String, serde_json::Value> = data
        .iter()
        .map(|(sid, a)| {
            (
                sid.clone(),
                serde_json::json!({ "bookmarks": a.bookmarks, "notes": a.notes }),
            )
        })
        .collect();
    let json = serde_json::to_string_pretty(&obj).map_err(|e| format!("serialize: {e}"))?;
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
            "aig-annotations-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn roundtrip_and_pruning() {
        let path = scratch("rt").join("annotations.json");
        let mut store = AnnotationStore::load_from(Some(path.clone()));
        assert!(store.get("s1").bookmarks.is_empty());

        let a = Annotations {
            bookmarks: vec!["u1".into(), "a2".into()],
            notes: "check the diff again".into(),
        };
        store.set("s1", &a);
        assert_eq!(store.get("s1"), a);

        // Reload from disk: the annotations survived.
        let reloaded = AnnotationStore::load_from(Some(path.clone()));
        assert_eq!(reloaded.get("s1"), a);

        // Clearing everything removes the entry entirely.
        store.set("s1", &Annotations::default());
        assert_eq!(store.get("s1"), Annotations::default());
        let reloaded = AnnotationStore::load_from(Some(path.clone()));
        assert!(
            !serde_json::to_string(&reloaded.data.keys().collect::<Vec<_>>())
                .unwrap()
                .contains("s1"),
            "pruned from the file too"
        );

        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn bookmarks_without_notes_survive() {
        // The loader requires "bookmarks" but treats a missing "notes" as
        // empty — hand-written/older files must not be dropped.
        let dir = scratch("partial");
        let path = dir.join("annotations.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"s1":{"bookmarks":["u1"]}}"#).unwrap();
        let store = AnnotationStore::load_from(Some(path));
        assert_eq!(
            store.get("s1"),
            Annotations {
                bookmarks: vec!["u1".into()],
                notes: String::new(),
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn corrupt_file_yields_empty_store() {
        let dir = scratch("bad");
        let path = dir.join("annotations.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "{corrupt").unwrap();
        let store = AnnotationStore::load_from(Some(path));
        assert!(store.get("any").bookmarks.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn in_memory_store_never_writes() {
        let mut store = AnnotationStore::load_from(None);
        store.set(
            "s1",
            &Annotations {
                bookmarks: vec!["x".into()],
                notes: String::new(),
            },
        );
        assert_eq!(store.get("s1").bookmarks, vec!["x".to_string()]);
        // No path -> no write attempted, no panic.
    }
}
