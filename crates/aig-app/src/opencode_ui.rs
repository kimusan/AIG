//! opencode backend glue (§15 multi-backend): background listing.
//!
//! `opencode api` calls take hundreds of milliseconds (CLI spawn + a
//! couple of paged reads), so the sidebar list refresh never runs them
//! on the UI thread: [`spawn_scan`] lists sessions and projects on a
//! background thread, converts them to shared `ProjectInfo` groups, and
//! drops the result in a slot the update loop polls
//! ([`take`]) — the same handoff pattern as the CLI version probe.
//!
//! The result distinguishes "no usable CLI" (missing or too old — the
//! sidebar shows its dedicated note) from real failures (surface as a
//! dim note under the list) from a working listing (replaces the
//! list).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use aig_core::{ProjectInfo, TranscriptEntry};

use crate::state::{OcDecision, OcPermCard};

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
        // A missing CLI is surfaced (not swallowed): the sidebar renders
        // the dedicated "install the CLI" note for it. The service is
        // brought up first if needed — with only the CLI installed
        // there is no service until something asks for one.
        let result = aig_opencode::ensure_service().and_then(|_| {
            aig_opencode::list_sessions().and_then(|sessions| {
                aig_opencode::list_projects()
                    .map(|projects| aig_opencode::group_projects(&sessions, &projects))
            })
        });
        set(result);
        ctx.request_repaint();
    });
}

// ---------------------------------------------------------------------------
// Live chat (§15 step 2): prompt, interrupt, permissions, polling.
// ---------------------------------------------------------------------------

/// One poll's outcome for a session the user has open.
/// What a poll fetches beyond the cheap `session_info` probe: the
/// message tail and the blocking cards (permissions, forms). While a
/// turn plausibly runs, both fetch on every poll — busy alone is
/// enough. Once the poll is STALLED (the stagnation tracker says
/// nothing has moved for many polls; the busy flag may be stuck
/// after an errored turn), only actual MOVEMENT fetches: on Windows
/// each fetch is a fresh CLI process boot (a full bun boot, 1–2 s+
/// of CPU), and a stuck-busy session ran four of them every five
/// seconds, visible in Task Manager. Movement restores the full
/// battery on the very next poll — a resumed turn is picked up at
/// turn speed, cards included.
///
/// Card safety: a NEW blocking card implies the turn resumed (the
/// tool call that needs permission is itself a message update), so
/// `moved` covers it — and a card that is already up keeps the
/// stagnation tracker at zero (`blocked` resets it), meaning stalled
/// polls never happen while a card waits on the user.
pub fn poll_scope(busy: bool, moved: bool, stalled: bool) -> (bool, bool) {
    if stalled {
        (moved, moved)
    } else {
        (moved || busy, busy)
    }
}

pub struct PollResult {
    pub session_id: String,
    /// The session's `time.updated` (change detection for the next poll).
    pub updated: i64,
    /// The service says a turn is running (busy > idle).
    pub busy: bool,
    /// Fetched transcript entries, ascending. `full` = replace the
    /// view outright; otherwise the caller merges them as a tail
    /// ([`aig_opencode::merge_tail`]).
    pub entries: Result<Vec<TranscriptEntry>, String>,
    pub full: bool,
    /// A permission request blocking this session, if any (polled only
    /// while busy — requests only exist mid-turn).
    pub permission: Option<OcPermCard>,
    /// A pending form (a question the agent asked) blocking this
    /// session, if any (polled only while busy — the question tool
    /// blocks mid-turn).
    pub form: Option<crate::state::OcFormCard>,
    /// Fresh token usage for the context meter (§15.4 step 4), when
    /// this poll fetched messages. None = nothing changed; the caller
    /// keeps the previous value.
    pub usage: Option<crate::state::OcUsage>,
    /// Full windowed reloads only (gap recovery): the load's
    /// next-older cursor, which replaces the view's. `None` = the
    /// window covers the whole session (or this is a tail poll, which
    /// doesn't touch the window).
    pub older_cursor: Option<String>,
}

static POLLS: Mutex<Vec<PollResult>> = Mutex::new(Vec::new());
static SENDS: Mutex<Vec<(String, Result<(), String>)>> = Mutex::new(Vec::new());
static CREATED: Mutex<Option<Result<aig_core::SessionSummary, String>>> = Mutex::new(None);
static CREATED_SET: AtomicBool = AtomicBool::new(false);

/// The initial message load for a just-opened opencode session
/// (the open itself must not block the UI thread). `updated` is the
/// newest message time, so the poll loop doesn't immediately refetch
/// what the load just delivered.
pub struct OpenResult {
    pub session_id: String,
    pub entries: Result<Vec<TranscriptEntry>, String>,
    /// Context-meter seeding (§15.4 step 4) from the loaded messages.
    pub usage: Option<crate::state::OcUsage>,
    /// Newest `time.updated` across the loaded messages.
    pub updated: i64,
    /// Whether the session was mid-turn at open time (kept in the view
    /// so a live session continues polling after the load lands).
    pub busy: bool,
    /// Windowed loads (big sessions): the next-older page's cursor —
    /// `None` when the window already covers the whole session.
    pub older_cursor: Option<String>,
}

static OPENS: Mutex<Vec<OpenResult>> = Mutex::new(Vec::new());

/// Drain landed initial loads.
pub fn take_opens() -> Vec<OpenResult> {
    std::mem::take(&mut *OPENS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// One landed older-page load (the transcript-top sentinel).
pub struct OlderResult {
    pub session_id: String,
    /// The page, oldest-first.
    pub entries: Result<Vec<TranscriptEntry>, String>,
    /// The next-older page's cursor (`None` at the session's start).
    pub older_cursor: Option<String>,
}

static OLDERS: Mutex<Vec<OlderResult>> = Mutex::new(Vec::new());

/// Drain landed older-page loads.
pub fn take_olders() -> Vec<OlderResult> {
    std::mem::take(&mut *OLDERS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// How many messages a windowed open loads: enough to fill a screen
/// many times over (the user reads the tail), small enough that the
/// per-frame layout of the whole window stays cheap and the open is a
/// single CLI spawn (on Windows each spawn is a fresh ~1-2 s process).
pub const OPEN_WINDOW: u32 = 200;

/// Fetch a session's newest messages off the UI thread. `cost` is the
/// session's own cost report (preferred for the context meter);
/// `busy` is whether it was mid-turn at open time. Big sessions load
/// windowed (see [`OPEN_WINDOW`]) — older messages fetch on demand
/// when the user scrolls to the top ([`spawn_older`]).
pub fn spawn_open(ctx: egui::Context, session_id: String, cost: Option<f64>, busy: bool) {
    std::thread::spawn(move || {
        let result = match aig_opencode::load_recent(&session_id, OPEN_WINDOW) {
            Ok(load) => OpenResult {
                updated: load.updated,
                usage: load.usage.map(|(context, output, msg_cost)| {
                    crate::state::OcUsage {
                        context,
                        output,
                        // The session's own cost report outranks the
                        // message's, as in oc_usage_of.
                        cost_usd: cost.filter(|c| *c > 0.0).or(Some(msg_cost)).unwrap_or(0.0),
                    }
                }),
                entries: Ok(load.entries),
                older_cursor: load.older_cursor,
                session_id,
                busy,
            },
            Err(e) => OpenResult {
                session_id,
                entries: Err(e),
                usage: None,
                updated: 0,
                busy,
                older_cursor: None,
            },
        };
        push(&OPENS, result);
        ctx.request_repaint();
    });
}

/// Fetch the next-older page of a windowed session (the transcript-top
/// sentinel). The page prepends on landing; the result carries the
/// next-older cursor. A failed fetch re-arms the same cursor so
/// scrolling up retries.
pub fn spawn_older(ctx: egui::Context, session_id: String, cursor: String) {
    std::thread::spawn(move || {
        let result = match aig_opencode::load_older(&session_id, &cursor) {
            Ok(load) => OlderResult {
                session_id,
                entries: Ok(load.entries),
                older_cursor: load.older_cursor,
            },
            Err(_) => OlderResult {
                session_id,
                entries: Err(String::new()),
                older_cursor: Some(cursor),
            },
        };
        push(&OLDERS, result);
        ctx.request_repaint();
    });
}

fn push<T>(slot: &Mutex<Vec<T>>, v: T) {
    if let Ok(mut g) = slot.lock() {
        g.push(v);
    }
}

/// Drain finished polls (one per session per cycle).
pub fn take_polls() -> Vec<PollResult> {
    std::mem::take(&mut *POLLS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Drain prompt/interrupt/reply outcomes.
pub fn take_sends() -> Vec<(String, Result<(), String>)> {
    std::mem::take(&mut *SENDS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// The created-session result of the last [`spawn_create`].
pub fn take_created() -> Option<Result<aig_core::SessionSummary, String>> {
    if !CREATED_SET.load(Ordering::Acquire) {
        return None;
    }
    if let Ok(mut g) = CREATED.lock() {
        CREATED_SET.store(false, Ordering::Release);
        return g.take();
    }
    None
}

/// Send a prompt (the turn runs on the service; poll for the result).
pub fn spawn_prompt(ctx: egui::Context, session_id: String, text: String) {
    std::thread::spawn(move || {
        let result = aig_opencode::prompt(&session_id, &text);
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Interrupt the running turn.
pub fn spawn_interrupt(ctx: egui::Context, session_id: String) {
    std::thread::spawn(move || {
        let result = aig_opencode::interrupt(&session_id);
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Answer a permission request (once/always/reject).
pub fn spawn_permission_reply(
    ctx: egui::Context,
    session_id: String,
    request_id: String,
    decision: OcDecision,
) {
    std::thread::spawn(move || {
        let result = aig_opencode::permission_reply(&session_id, &request_id, decision.api());
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Submit a pending form's answers (a question the agent asked).
pub fn spawn_form_reply(
    ctx: egui::Context,
    session_id: String,
    form_id: String,
    answer: serde_json::Value,
) {
    std::thread::spawn(move || {
        let result = aig_opencode::form_reply(&session_id, &form_id, &answer);
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Dismiss a pending form: the question tool treats the cancel as
/// "The user dismissed this question".
pub fn spawn_form_cancel(ctx: egui::Context, session_id: String, form_id: String) {
    std::thread::spawn(move || {
        let result = aig_opencode::form_cancel(&session_id, &form_id);
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Compact a session. The summarization runs like a turn on the
/// service; the outcome lands in the sends slot (the caller sets the
/// busy/grace flags so the poll loop tracks the compaction turn).
pub fn spawn_compact(ctx: egui::Context, session_id: String) {
    std::thread::spawn(move || {
        let result = aig_opencode::compact(&session_id);
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Run a slash command (§15.4 step 4) — the service's command
/// endpoint behind `/name args`. Runs like a turn; outcome in the
/// sends slot.
pub fn spawn_command(ctx: egui::Context, session_id: String, name: String, text: String) {
    std::thread::spawn(move || {
        let result = aig_opencode::run_command(&session_id, &name, &text);
        push(&SENDS, (session_id, result));
        ctx.request_repaint();
    });
}

/// Fork a session through the service (§15.4 step 4) and report the
/// new session through the created-slot handoff ([`take_created`]):
/// it opens on arrival exactly like a freshly created one. The fork
/// stays in the source session's project.
pub fn spawn_fork(ctx: egui::Context, source: aig_core::SessionSummary) {
    std::thread::spawn(move || {
        let result = aig_opencode::fork(&source.session_id).map(|session| {
            let canonical = source
                .project_path
                .clone()
                .unwrap_or_default()
                .display()
                .to_string();
            let projects = vec![aig_opencode::OcProject {
                id: session.project_id.clone(),
                canonical,
            }];
            aig_opencode::session_summary(&session, &projects)
        });
        if let Ok(mut g) = CREATED.lock() {
            *g = Some(result);
            CREATED_SET.store(true, Ordering::Release);
        }
        ctx.request_repaint();
    });
}

/// Poll one session: cheap change detection first (session info), then
/// a message fetch only if something moved, plus pending permission
/// requests while a turn runs.
pub fn spawn_poll(ctx: egui::Context, session_id: String, known_updated: i64, stalled: bool) {
    std::thread::spawn(move || {
        let result = match aig_opencode::session_info(&session_id) {
            Err(e) => Err(e),
            Ok(info) => {
                let busy = match (info.time.busy, info.time.idle) {
                    (Some(busy), Some(idle)) => busy > idle,
                    (Some(_), None) => true,
                    _ => false,
                };
                // Assigned inside the message fetch below.
                let mut usage: Option<crate::state::OcUsage> = None;
                let moved = info.time.updated.unwrap_or(0) != known_updated;
                // What this poll fetches beyond the probe: stalled
                // polls (a possibly-stuck busy flag) only fetch on
                // movement — see poll_scope.
                let (fetch_messages, fetch_cards) = poll_scope(busy, moved, stalled);
                let entries = if fetch_messages {
                    aig_opencode::latest_messages(&session_id, 100).map(|msgs| {
                        // The meter reads the latest assistant
                        // message's usage (input + cache read is the
                        // full context); the session's own cost is
                        // preferred when the service reports one.
                        usage = crate::state::oc_usage_of(&msgs, info.cost.filter(|c| *c > 0.0));
                        aig_opencode::transcript_entries(&msgs, &session_id)
                    })
                } else {
                    Ok(Vec::new())
                };
                let permission = if fetch_cards {
                    aig_opencode::permission_requests()
                        .unwrap_or_default()
                        .into_iter()
                        .find(|r| r.session_id == session_id)
                        .map(|r| OcPermCard {
                            id: r.id,
                            action: r.action,
                            resources: r.resources,
                            message: r.message,
                        })
                } else {
                    None
                };
                let form = if fetch_cards {
                    aig_opencode::forms(&session_id)
                        .unwrap_or_default()
                        .into_iter()
                        .next()
                        .map(crate::state::OcFormCard::new)
                } else {
                    None
                };
                Ok(PollResult {
                    session_id: session_id.clone(),
                    updated: info.time.updated.unwrap_or(known_updated),
                    busy,
                    entries,
                    full: false,
                    permission,
                    form,
                    usage,
                    older_cursor: None,
                })
            }
        };
        match result {
            Ok(r) => push(&POLLS, r),
            Err(e) => push(
                &POLLS,
                PollResult {
                    session_id,
                    updated: known_updated,
                    // Stop the poll loop: a failed poll usually means
                    // the session is gone (deleted elsewhere) or the
                    // service is unreachable — endless retries would
                    // spin. The error shows under the composer; the
                    // next prompt restarts the loop.
                    busy: false,
                    entries: Err(e),
                    full: false,
                    permission: None,
                    form: None,
                    usage: None,
                    older_cursor: None,
                },
            ),
        }
        ctx.request_repaint();
    });
}

/// Full reload after a tail merge found a gap (more new messages than
/// one fetch covers). Delivered as a `full` poll result.
/// Reload a session's window after a tail-merge gap (more new
/// messages arrived than one fetch covers): the newest
/// [`OPEN_WINDOW`] messages again, replacing the view and resetting
/// the older-cursor — same shape as the initial open, so the reload
/// is one CLI spawn and the window stays memory-bounded.
pub fn spawn_full_load(ctx: egui::Context, session_id: String, updated: i64) {
    std::thread::spawn(move || {
        let result = match aig_opencode::load_recent(&session_id, OPEN_WINDOW) {
            Ok(load) => PollResult {
                session_id: session_id.clone(),
                updated,
                busy: false,
                entries: Ok(load.entries),
                full: true,
                permission: None,
                form: None,
                usage: load
                    .usage
                    .map(|(context, output, msg_cost)| crate::state::OcUsage {
                        context,
                        output,
                        cost_usd: msg_cost,
                    }),
                older_cursor: load.older_cursor,
            },
            Err(e) => PollResult {
                session_id,
                updated,
                busy: false,
                entries: Err(e),
                full: true,
                permission: None,
                form: None,
                usage: None,
                older_cursor: None,
            },
        };
        push(&POLLS, result);
        ctx.request_repaint();
    });
}

/// Create a session rooted at `directory` and report it as a summary
/// ready to open ([`take_created`]).
pub fn spawn_create(ctx: egui::Context, directory: String) {
    std::thread::spawn(move || {
        let result = aig_opencode::create_session(&directory, None).map(|session| {
            // The create response carries its own location; use the
            // requested directory as the project path.
            let projects = vec![aig_opencode::OcProject {
                id: session.project_id.clone(),
                canonical: directory.clone(),
            }];
            aig_opencode::session_summary(&session, &projects)
        });
        if let Ok(mut g) = CREATED.lock() {
            *g = Some(result);
            CREATED_SET.store(true, Ordering::Release);
        }
        ctx.request_repaint();
    });
}

// ---------------------------------------------------------------------------
// Ecosystem fetch (§15 step 3): the catalogues behind the opencode
// section of Preferences, gathered in one background pass.
// ---------------------------------------------------------------------------

static ECO: Mutex<Option<Result<crate::state::OcEcosystem, String>>> = Mutex::new(None);
static ECO_SET: AtomicBool = AtomicBool::new(false);

/// The finished ecosystem fetch (None until the background thread
/// reports). Fetched once per view of the opencode section.
pub fn take_ecosystem() -> Option<Result<crate::state::OcEcosystem, String>> {
    if !ECO_SET.load(Ordering::Acquire) {
        return None;
    }
    if let Ok(mut g) = ECO.lock() {
        ECO_SET.store(false, Ordering::Release);
        return g.take();
    }
    None
}

/// Fetch the six ecosystem catalogues on a background thread and
/// report via [`take_ecosystem`]. Each catalogue degrades
/// independently: a broken endpoint empties just its tab instead of
/// failing the whole fetch — but if every single one failed (service
/// unreachable), that surfaces as an error rather than six
/// suspiciously-empty tabs.
pub fn spawn_ecosystem(ctx: egui::Context) {
    fn soft<T: Default>(r: Result<Vec<T>, String>) -> Vec<T> {
        r.unwrap_or_default()
    }
    std::thread::spawn(move || {
        // Same service contract as the session scan: bring the daemon up
        // if the CLI is present but nothing is serving.
        if let Err(e) = aig_opencode::ensure_service() {
            if let Ok(mut slot) = ECO.lock() {
                *slot = Some(Err(e));
                ECO_SET.store(true, Ordering::Release);
            }
            ctx.request_repaint();
            return;
        }
        let results = (
            aig_opencode::agents(),
            aig_opencode::models(),
            aig_opencode::default_model(),
            aig_opencode::commands(),
            aig_opencode::mcp_servers(),
            aig_opencode::plugins(),
            aig_opencode::config_layers(),
        );
        // `md` (default model) is advisory and deliberately excluded
        // from the all-failed check.
        let (a, mo, _md, c, m, p, g) = &results;
        let result =
            if a.is_err() && mo.is_err() && c.is_err() && m.is_err() && p.is_err() && g.is_err() {
                Err(a
                    .as_ref()
                    .err()
                    .cloned()
                    .unwrap_or_else(|| "every opencode catalogue failed".into()))
            } else {
                let (a, mo, md, c, m, p, g) = results;
                Ok(crate::state::OcEcosystem {
                    agents: soft(a),
                    models: soft(mo),
                    // The default-model endpoint is advisory: a failure
                    // just omits the "default" card, never errors.
                    default_model: md.ok(),
                    commands: soft(c),
                    mcp: soft(m),
                    plugins: soft(p),
                    config: soft(g),
                })
            };
        if let Ok(mut slot) = ECO.lock() {
            *slot = Some(result);
            ECO_SET.store(true, Ordering::Release);
        }
        ctx.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::poll_scope;

    /// A live turn fetches the full battery every poll; a stalled poll
    /// (stuck busy flag) fetches only on movement — on Windows every
    /// fetch is a fresh CLI process boot, and four boots every five
    /// seconds was 8–12% CPU in Task Manager.
    #[test]
    fn poll_scope_stalled_fetches_only_on_movement() {
        // Live turn (not stalled): busy alone fetches everything.
        assert_eq!(poll_scope(true, false, false), (true, true));
        assert_eq!(poll_scope(true, true, false), (true, true));
        // Idle: nothing to fetch.
        assert_eq!(poll_scope(false, false, false), (false, false));
        // Movement with an idle service: the tail, no cards.
        assert_eq!(poll_scope(false, true, false), (true, false));
        // Stalled (stuck busy, nothing moving): the cheap probe only.
        assert_eq!(
            poll_scope(true, false, true),
            (false, false),
            "a stalled poll must not spawn the fetch battery"
        );
        // Stalled but the transcript moved: full battery, cards
        // included — a resumed turn is picked up immediately.
        assert_eq!(poll_scope(true, true, true), (true, true));
        assert_eq!(poll_scope(false, true, true), (true, true));
    }
}
