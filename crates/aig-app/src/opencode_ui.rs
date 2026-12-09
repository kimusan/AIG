//! opencode backend glue (§15 multi-backend): background listing.
//!
//! `opencode api` calls take hundreds of milliseconds (CLI spawn + a
//! couple of paged reads), so the sidebar list refresh never runs them
//! on the UI thread: [`spawn_scan`] lists sessions and projects on a
//! background thread, converts them to shared `ProjectInfo` groups, and
//! drops the result in a slot the update loop polls
//! ([`take`]) — the same handoff pattern as the CLI version probe.
//!
//! The result distinguishes "opencode isn't installed/running" (quiet —
//! the sidebar just shows no opencode section) from real failures
//! (surface as a dim note under the list).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use aig_core::ProjectInfo;

static PROJECTS: Mutex<Option<Result<Vec<ProjectInfo>, String>>> = Mutex::new(None);
static SET: AtomicBool = AtomicBool::new(false);

fn set(v: Result<Vec<ProjectInfo>, String>) {
    if let Ok(mut g) = PROJECTS.lock() {
        *g = Some(v);
        SET.store(true, Ordering::Release);
    }
}

/// Apply a finished scan (None until the background thread reports).
pub fn take() -> Option<Result<Vec<ProjectInfo>, String>> {
    if !SET.load(Ordering::Acquire) {
        return None;
    }
    if let Ok(mut g) = PROJECTS.lock() {
        SET.store(false, Ordering::Release);
        return g.take();
    }
    None
}

/// List opencode sessions+projects on a background thread and report
/// via [`take`]. "Could not start `opencode`" (nothing installed / not
/// on PATH) is reported as a quiet Ok(vec![]).
pub fn spawn_scan(ctx: egui::Context) {
    std::thread::spawn(move || {
        let result = match aig_opencode::list_sessions() {
            Err(e) if e.contains("could not start") => Ok(Vec::new()),
            Err(e) => Err(e),
            Ok(sessions) => match aig_opencode::list_projects() {
                Ok(projects) => Ok(aig_opencode::group_projects(&sessions, &projects)),
                Err(e) => Err(e),
            },
        };
        set(result);
        ctx.request_repaint();
    });
}
