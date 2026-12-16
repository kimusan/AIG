//! Background watcher for claude-cli session files.
//!
//! Watches `~/.claude` recursively (covers `projects/<dir>/*.jsonl` creation
//! and appends). Events are debounced in `take_dirty()`: the UI consumes the
//! dirty flag only after writes have been quiet for a short window, then
//! rescans. A poll fallback covers the case where `~/.claude` doesn't exist
//! yet (fresh install): it waits for the directory to appear, then the main
//! watcher takes over on the next refresh cycle.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use aig_core::ClaudePaths;
use notify::{Event, RecursiveMode, Watcher};

const DEBOUNCE: Duration = Duration::from_millis(400);
/// How often the existence-poll fallback checks for `~/.claude`.
const POLL_INTERVAL: Duration = Duration::from_secs(2);

pub struct SessionWatcher {
    dirty: Arc<AtomicBool>,
    last_event: Arc<Mutex<Option<Instant>>>,
    /// Kept alive to keep the watch active.
    _watcher: Option<notify::RecommendedWatcher>,
}

impl SessionWatcher {
    /// Start watching. `repaint` is called (from the watcher thread) whenever
    /// something changed, so the egui loop wakes up to consume the event.
    pub fn start(paths: &ClaudePaths, repaint: impl Fn() + Send + Sync + 'static) -> Self {
        let repaint = Arc::new(repaint) as Arc<dyn Fn() + Send + Sync>;
        let dirty = Arc::new(AtomicBool::new(false));
        let last_event: Arc<Mutex<Option<Instant>>> = Arc::new(Mutex::new(None));

        let watcher = watch_dir(
            &paths.user_dir,
            dirty.clone(),
            last_event.clone(),
            repaint.clone(),
        );

        if watcher.is_none() {
            // `~/.claude` doesn't exist yet: poll until it does, then just
            // mark dirty — the app re-creates the watcher on refresh.
            let dirty = dirty.clone();
            let last_event = last_event.clone();
            let dir = paths.user_dir.clone();
            let repaint = repaint.clone();
            std::thread::spawn(move || {
                while !dir.is_dir() {
                    std::thread::sleep(POLL_INTERVAL);
                }
                mark_dirty(&dirty, &last_event);
                repaint();
            });
        }

        SessionWatcher {
            dirty,
            last_event,
            _watcher: watcher,
        }
    }

    /// True if a watch could not be installed and `~/.claude` is still
    /// missing (the app should retry `start` after a refresh).
    pub fn needs_retry(&self) -> bool {
        self._watcher.is_none()
    }

    /// Consume the dirty flag if writes have been quiet long enough.
    pub fn take_dirty(&self) -> bool {
        if !self.dirty.load(Ordering::Relaxed) {
            return false;
        }
        let last = *self.last_event.lock().unwrap();
        match last {
            Some(t) if t.elapsed() < DEBOUNCE => false,
            _ => {
                self.dirty.store(false, Ordering::Relaxed);
                true
            }
        }
    }

    /// True when events arrived but the debounce window hasn't elapsed yet —
    /// the caller should schedule another frame.
    pub fn pending(&self) -> bool {
        self.dirty.load(Ordering::Relaxed)
    }
}

fn watch_dir(
    dir: &Path,
    dirty: Arc<AtomicBool>,
    last_event: Arc<Mutex<Option<Instant>>>,
    repaint: Arc<dyn Fn() + Send + Sync>,
) -> Option<notify::RecommendedWatcher> {
    if !dir.is_dir() {
        return None;
    }
    let mut watcher = notify::recommended_watcher(move |res: Result<Event, notify::Error>| {
        // Only session-relevant writes: anything under projects/ plus the
        // top-level state file. Access events (reads, directory opens)
        // are NOT writes — our own rescan walks the tree with
        // read_dir, and feeding those events back would mark dirty →
        // rescan → more Access events: a self-sustaining
        // repaint-and-rescan loop (~18 Hz measured).
        let relevant = match &res {
            Ok(ev) => {
                let is_write = !matches!(ev.kind, notify::EventKind::Access(_));
                is_write
                    && ev.paths.iter().any(|p| {
                        p.to_string_lossy().contains("projects")
                            || p.file_name().is_some_and(|n| n == ".claude.json")
                    })
            }
            Err(_) => true, // e.g. watch removed: rescan to be safe
        };
        if relevant {
            mark_dirty(&dirty, &last_event);
            repaint();
        }
    })
    .ok()?;
    if watcher.watch(dir, RecursiveMode::Recursive).is_err() {
        return None;
    }
    Some(watcher)
}

fn mark_dirty(dirty: &AtomicBool, last_event: &Mutex<Option<Instant>>) {
    *last_event.lock().unwrap() = Some(Instant::now());
    dirty.store(true, Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debounce_consumes_after_quiet() {
        let w = SessionWatcher {
            dirty: Arc::new(AtomicBool::new(false)),
            last_event: Arc::new(Mutex::new(None)),
            _watcher: None,
        };
        assert!(!w.take_dirty());
        assert!(!w.pending());

        mark_dirty(&w.dirty, &w.last_event);
        assert!(w.pending());
        // Too recent: not consumed yet.
        assert!(!w.take_dirty());
        assert!(w.pending());

        // Age the event past the debounce window.
        *w.last_event.lock().unwrap() = Some(Instant::now() - DEBOUNCE - Duration::from_millis(1));
        assert!(w.take_dirty());
        assert!(!w.pending());
        assert!(!w.take_dirty());
    }

    /// End-to-end: a real filesystem write under a watched `.claude/projects`
    /// must set the dirty flag (exercises the actual notify backend).
    #[test]
    fn real_watch_fires_on_session_write() {
        let home = std::env::temp_dir().join(format!(
            "aig-watch-e2e-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let projects = home.join(".claude/projects/-tmp-watch-proj");
        std::fs::create_dir_all(&projects).unwrap();
        let paths = ClaudePaths::with_home(&home);

        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let w = SessionWatcher::start(&paths, move || {
            let _ = tx.send(());
        });
        assert!(
            !w.needs_retry(),
            "watcher should install on an existing dir"
        );

        // Give the watch a moment to arm, then write a session file.
        std::thread::sleep(Duration::from_millis(300));
        std::fs::write(
            projects.join("sess.jsonl"),
            concat!(
                r#"{"type":"user","sessionId":"sess","uuid":"u1","cwd":"/tmp/watch-proj","message":{"role":"user","content":"hi"}}"#,
                "\n",
            ),
        )
        .unwrap();

        // The repaint callback must fire within a generous timeout.
        rx.recv_timeout(Duration::from_secs(5))
            .expect("watcher did not react to the session file write");
        assert!(w.pending());

        std::fs::remove_dir_all(&home).ok();
    }
}
