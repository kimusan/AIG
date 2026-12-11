//! System tray (roadmap 26): detached background sessions monitored and
//! controlled from the desktop environment.
//!
//! Platform backends, each cfg-gated:
//! - Linux: `ksni` (pure Rust, DBus StatusNotifierItem). `spawn()` fails
//!   gracefully when no StatusNotifierWatcher exists (GNOME without the
//!   extension, headless sessions) — the app then reports "tray
//!   unavailable" in Preferences instead of the icon just vanishing.
//! - Windows: `tray-icon` (native Shell_NotifyIcon; always available).
//! - Other platforms: no-op backend ("not supported here yet").
//!
//! The controller is deliberately simple: the app pushes a session
//! snapshot every frame (a no-op when unchanged) and polls commands
//! (Show / Toggle / Quit / Open / Stop) back, mirroring the
//! search-worker pattern. On Windows the crate's event handlers (not
//! channels) forward icon clicks and menu picks onto that command
//! channel and nudge the egui loop awake — tray events arrive through
//! the main-thread window procedure, which the egui loop otherwise
//! only notices on its next frame for unrelated reasons.

use std::sync::{mpsc, Arc, Mutex};

/// One detached chat as the tray shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraySession {
    /// Stable chat id (`ChatTab::id`) — tab indices shift, ids don't.
    pub id: u64,
    pub title: String,
    /// A turn is currently running (●) or the driver idled/exited (○).
    pub running: bool,
}

/// Actions the tray user picked; drained by the app each frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayCommand {
    /// "Show AIG": un-hide and focus the window.
    Show,
    /// Left-click on the icon: flip the window's visibility — hide an
    /// open window, bring a hidden one back.
    Toggle,
    /// "Quit": stop every driver and exit (even while hidden in tray).
    Quit,
    /// Re-attach a background session as a tab.
    OpenChat(u64),
    /// Stop a background session's driver and close it for good.
    StopChat(u64),
}

/// Tray availability for the Preferences row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TrayStatus {
    /// Spawn in flight (ksni registers asynchronously).
    #[default]
    Starting,
    Active,
    /// Why: no StatusNotifierWatcher on DBus, backend error, …
    Unavailable(String),
}

/// Whether a window can be hidden and re-shown on this platform/session.
///
/// winit's Wayland backend cannot: `set_visible` is a no-op there ("Not
/// possible on Wayland" — the XDG protocol has no way to withdraw a
/// window without destroying it), and unminimize is ignored. X11 and
/// Windows support it, so close-to-tray works by hiding there. On
/// Wayland the app must instead let the window close and keep running
/// tray-only, re-creating the window when the tray says Show.
pub fn window_can_hide() -> bool {
    // winit 0.30 picks Wayland whenever WAYLAND_DISPLAY is set (the
    // WINIT_UNIX_BACKEND override no longer exists).
    #[cfg(target_os = "linux")]
    {
        can_hide_with_wayland(std::env::var_os("WAYLAND_DISPLAY").is_some())
    }
    #[cfg(not(target_os = "linux"))]
    {
        true
    }
}

/// The decision core of [`window_can_hide`], factored for tests.
/// Linux-only: on every other platform the answer is unconditionally
/// yes and the helper would be dead code.
#[cfg(target_os = "linux")]
pub fn can_hide_with_wayland(wayland: bool) -> bool {
    !wayland
}

/// The tray icon, painted in code (no asset files): a rounded dark slate
/// square with the app's "● live" dot — recognizable at 16px and 32px.
/// Returns pixels as (A, R, G, B) tuples.
pub fn icon_pixels(size: i32) -> Vec<(u8, u8, u8, u8)> {
    let bg: (u8, u8, u8) = (37, 38, 48);
    let dot: (u8, u8, u8) = (245, 158, 11);
    let mut out = Vec::with_capacity((size * size) as usize);
    let f = size as f32;
    let radius = f * 0.25;
    let corner = radius * radius;
    let dot_r = f * 0.22;
    let dot_c = (f / 2.0, f / 2.0);
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            // Rounded-rect coverage: distance to the nearest corner arc.
            let cx = px.clamp(radius, f - radius);
            let cy = py.clamp(radius, f - radius);
            let inside = (px - cx) * (px - cx) + (py - cy) * (py - cy) <= corner;
            let (rgb, a) = if !inside {
                ((0, 0, 0), 0)
            } else {
                let dx = px - dot_c.0;
                let dy = py - dot_c.1;
                if dx * dx + dy * dy <= dot_r * dot_r {
                    (dot, 255)
                } else {
                    (bg, 255)
                }
            };
            out.push((a, rgb.0, rgb.1, rgb.2));
        }
    }
    out
}

/// Menu label for a background session: "● title" while running, "○ title"
/// when idle — same glyphs as the tab bar / background strip.
pub fn session_label(s: &TraySession) -> String {
    format!("{} {}", if s.running { "●" } else { "○" }, s.title)
}

/// Cross-platform tray controller. `sync_sessions` publishes the current
/// background-session snapshot; `poll` returns user actions.
pub struct Tray {
    sessions: Arc<Mutex<Vec<TraySession>>>,
    commands_rx: mpsc::Receiver<TrayCommand>,
    status: Arc<Mutex<TrayStatus>>,
    inner: TrayInner,
}

impl Tray {
    /// Start the platform backend. On Linux this spawns the ksni service
    /// on a helper thread (its result lands in `status` a moment later);
    /// on Windows the icon is created directly (the eframe message pump
    /// serves it) and `ctx` is kept so tray clicks — which arrive through
    /// the main-thread window procedure, not the egui loop — can wake
    /// that loop; without the repaint nudge the commands would sit
    /// undrained until the next frame for unrelated reasons.
    pub fn start(ctx: &egui::Context) -> Self {
        let (tx, commands_rx) = mpsc::channel();
        let sessions = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(Mutex::new(TrayStatus::Starting));
        let inner = TrayInner::new(&tx, ctx, &sessions, &status);
        Self {
            sessions,
            commands_rx,
            status,
            inner,
        }
    }

    /// Publish the background-session snapshot. A no-op when nothing
    /// changed; a change re-reads the tray menu (Linux) or rebuilds it
    /// (Windows).
    pub fn sync_sessions(&self, sessions: Vec<TraySession>) {
        {
            let mut guard = self.sessions.lock().expect("tray session lock");
            if *guard == sessions {
                return;
            }
            *guard = sessions;
        }
        self.inner.refresh();
    }

    /// User actions since the last poll.
    pub fn poll(&self) -> Vec<TrayCommand> {
        let mut out = Vec::new();
        while let Ok(cmd) = self.commands_rx.try_recv() {
            out.push(cmd);
        }
        out.extend(self.inner.poll());
        out
    }

    /// Block until a tray command arrives or the timeout elapses — the
    /// window-less phase on Wayland has no egui loop to poll with, so
    /// main() waits on the tray directly. None = timeout (keep waiting)
    /// or the channel's sender side is gone.
    pub fn wait(&self, timeout: std::time::Duration) -> Option<TrayCommand> {
        self.commands_rx.recv_timeout(timeout).ok()
    }

    /// Current availability (Preferences row).
    pub fn status(&self) -> TrayStatus {
        self.status.lock().expect("tray status lock").clone()
    }
}

// ---------------------------------------------------------------------------
// Linux: ksni (DBus StatusNotifierItem)
// ---------------------------------------------------------------------------
#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use ksni::blocking::TrayMethods;
    use std::sync::mpsc::Sender;

    pub struct KsniTray {
        pub sessions: Arc<Mutex<Vec<TraySession>>>,
        pub commands: Sender<TrayCommand>,
    }

    impl ksni::Tray for KsniTray {
        fn id(&self) -> String {
            "aig".into()
        }
        fn title(&self) -> String {
            "AIG".into()
        }

        /// Left-click toggles the window, mirroring the Windows backend
        /// (close-to-tray needs a way back in).
        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.commands.send(TrayCommand::Toggle);
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            let size = 32;
            let data: Vec<u8> = icon_pixels(size)
                .into_iter()
                .flat_map(|(a, r, g, b)| [a, r, g, b])
                .collect();
            vec![ksni::Icon {
                width: size,
                height: size,
                data,
            }]
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            let sessions = self.sessions.lock().expect("tray session lock");
            ksni::ToolTip {
                title: "AIG".into(),
                description: if sessions.is_empty() {
                    "claude & opencode sessions".into()
                } else {
                    format!(
                        "{} background session{}",
                        sessions.len(),
                        if sessions.len() == 1 { "" } else { "s" }
                    )
                },
                ..Default::default()
            }
        }

        fn menu(&self) -> Vec<ksni::menu::MenuItem<Self>> {
            use ksni::menu::{MenuItem, StandardItem};
            let sessions = self.sessions.lock().expect("tray session lock").clone();
            let mut items: Vec<ksni::menu::MenuItem<Self>> = vec![
                MenuItem::Standard(StandardItem {
                    label: "Show AIG".into(),
                    activate: Box::new(|t| {
                        let _ = t.commands.send(TrayCommand::Show);
                    }),
                    ..Default::default()
                }),
                MenuItem::Separator,
            ];
            if sessions.is_empty() {
                items.push(MenuItem::Standard(StandardItem {
                    label: "No background sessions".into(),
                    enabled: false,
                    ..Default::default()
                }));
            } else {
                for s in &sessions {
                    let id = s.id;
                    items.push(MenuItem::Standard(StandardItem {
                        label: session_label(s),
                        activate: Box::new(move |t| {
                            let _ = t.commands.send(TrayCommand::OpenChat(id));
                        }),
                        ..Default::default()
                    }));
                    items.push(MenuItem::Standard(StandardItem {
                        label: format!("  stop — {}", s.title),
                        activate: Box::new(move |t| {
                            let _ = t.commands.send(TrayCommand::StopChat(id));
                        }),
                        ..Default::default()
                    }));
                }
            }
            items.push(MenuItem::Separator);
            items.push(MenuItem::Standard(StandardItem {
                label: "Quit".into(),
                activate: Box::new(|t| {
                    let _ = t.commands.send(TrayCommand::Quit);
                }),
                ..Default::default()
            }));
            items
        }
    }

    pub struct Backend {
        handle: Option<ksni::blocking::Handle<KsniTray>>,
    }

    impl Backend {
        /// Spawn the ksni service. Registration talks to DBus, so it runs
        /// on a helper thread; the handle (or the error) lands in the
        /// shared backend slot / status a moment later — the UI never
        /// blocks on it.
        pub fn start(
            commands: &Sender<TrayCommand>,
            sessions: &Arc<Mutex<Vec<TraySession>>>,
            status: &Arc<Mutex<TrayStatus>>,
        ) -> Arc<Mutex<Self>> {
            let shared = Arc::new(Mutex::new(Backend { handle: None }));
            let weak = Arc::downgrade(&shared);
            let tray = KsniTray {
                sessions: Arc::clone(sessions),
                commands: commands.clone(),
            };
            let status = Arc::clone(status);
            std::thread::spawn(move || match tray.spawn() {
                Ok(h) => {
                    if let Some(backend) = weak.upgrade() {
                        backend.lock().expect("tray handle lock").handle = Some(h);
                    }
                    *status.lock().expect("tray status lock") = TrayStatus::Active;
                }
                Err(e) => {
                    *status.lock().expect("tray status lock") =
                        TrayStatus::Unavailable(e.to_string());
                }
            });
            shared
        }

        /// Bump the ksni service: it re-reads `menu`/`tool_tip` from the
        /// shared session snapshot.
        pub fn refresh(&self) {
            if let Some(handle) = &self.handle {
                let _ = handle.update(|_tray| ());
            }
        }
    }
}

#[cfg(target_os = "linux")]
struct TrayInner {
    backend: Arc<Mutex<imp::Backend>>,
}

#[cfg(target_os = "linux")]
impl TrayInner {
    fn new(
        tx: &mpsc::Sender<TrayCommand>,
        _ctx: &egui::Context,
        sessions: &Arc<Mutex<Vec<TraySession>>>,
        status: &Arc<Mutex<TrayStatus>>,
    ) -> Self {
        TrayInner {
            backend: imp::Backend::start(tx, sessions, status),
        }
    }

    fn refresh(&self) {
        self.backend.lock().expect("tray backend lock").refresh();
    }

    fn poll(&self) -> Vec<TrayCommand> {
        // ksni menu actions arrive on the mpsc channel handled by Tray.
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Windows: tray-icon (native Shell_NotifyIcon)
// ---------------------------------------------------------------------------
#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
    use tray_icon::{TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Backend {
        tray: Option<TrayIcon>,
    }

    fn encode(cmd: TrayCommand) -> String {
        match cmd {
            TrayCommand::Show => "show".into(),
            // Not reachable from the menu (the icon-click handler sends
            // Toggle directly); a stable id keeps the match exhaustive.
            TrayCommand::Toggle => "toggle".into(),
            TrayCommand::Quit => "quit".into(),
            TrayCommand::OpenChat(id) => format!("open:{id}"),
            TrayCommand::StopChat(id) => format!("stop:{id}"),
        }
    }

    /// Reverse of [`encode`]: menu ids carry their command (the disabled
    /// placeholder and unknown ids decode to None).
    fn decode(id: &str) -> Option<TrayCommand> {
        match id {
            "show" => Some(TrayCommand::Show),
            "quit" => Some(TrayCommand::Quit),
            _ => id
                .strip_prefix("open:")
                .and_then(|n| n.parse().ok())
                .map(TrayCommand::OpenChat)
                .or_else(|| {
                    id.strip_prefix("stop:")
                        .and_then(|n| n.parse().ok())
                        .map(TrayCommand::StopChat)
                }),
        }
    }

    impl Backend {
        pub fn new(
            commands: &mpsc::Sender<TrayCommand>,
            status: &Arc<Mutex<TrayStatus>>,
            ctx: &egui::Context,
        ) -> Self {
            let size = 32;
            let rgba: Vec<u8> = icon_pixels(size)
                .into_iter()
                .flat_map(|(a, r, g, b)| [r, g, b, a])
                .collect();
            let icon = tray_icon::Icon::from_rgba(rgba, size as u32, size as u32)
                .map_err(|e| e.to_string());
            match icon {
                Ok(icon) => match TrayIconBuilder::new()
                    .with_icon(icon)
                    .with_tooltip("AIG — claude & opencode sessions")
                    .build()
                {
                    Ok(tray) => {
                        // tray-icon delivers events from its own main-thread
                        // window procedure — the egui loop only drains them
                        // on its next frame, and while a handler is set the
                        // crate's channel delivery is DISABLED. So route
                        // both event kinds through handlers: decode to a
                        // TrayCommand, send it on the app's channel, and
                        // request a repaint so the loop wakes to drain it
                        // (without that nudge, clicks while the window is
                        // hidden would sit unnoticed until some unrelated
                        // frame).
                        let tx = commands.clone();
                        let ctx_clicks = ctx.clone();
                        TrayIconEvent::set_event_handler(Some(move |ev| {
                            // Left single/double click toggles the window
                            // (button state is ignored: the Up event after
                            // a click must not double-toggle).
                            let toggle = matches!(
                                ev,
                                TrayIconEvent::Click {
                                    button: tray_icon::MouseButton::Left,
                                    ..
                                } | TrayIconEvent::DoubleClick {
                                    button: tray_icon::MouseButton::Left,
                                    ..
                                }
                            );
                            if toggle {
                                let _ = tx.send(TrayCommand::Toggle);
                            }
                            ctx_clicks.request_repaint();
                        }));
                        let tx = commands.clone();
                        let ctx_menus = ctx.clone();
                        MenuEvent::set_event_handler(Some(Arc::new(move |ev| {
                            if let Some(cmd) = decode(&ev.id.0) {
                                let _ = tx.send(cmd);
                            }
                            ctx_menus.request_repaint();
                        })));

                        *status.lock().expect("tray status lock") = TrayStatus::Active;
                        let mut backend = Backend { tray: Some(tray) };
                        // Attach the initial menu right away: right-click
                        // shows nothing until a menu is set, and the
                        // session snapshot only rebuilds it on CHANGE —
                        // the empty→empty startup sync never would.
                        backend.refresh(&[]);
                        backend
                    }
                    Err(e) => {
                        *status.lock().expect("tray status lock") =
                            TrayStatus::Unavailable(e.to_string());
                        Backend { tray: None }
                    }
                },
                Err(e) => {
                    *status.lock().expect("tray status lock") = TrayStatus::Unavailable(e);
                    Backend { tray: None }
                }
            }
        }

        /// Rebuild the context menu from the session snapshot.
        pub fn refresh(&mut self, sessions: &[TraySession]) {
            let Some(tray) = &self.tray else {
                return;
            };
            let menu = Menu::new();
            let push = |menu: &Menu, label: &str, cmd: TrayCommand, enabled: bool| {
                // The id encodes the command; the MenuEvent handler decodes
                // it back (menu ids are the only payload muda delivers).
                let item = MenuItem::with_id(MenuId::new(encode(cmd)), label, enabled, None);
                let _ = menu.append(&item);
            };
            push(&menu, "Show AIG", TrayCommand::Show, true);
            let _ = menu.append(&PredefinedMenuItem::separator());
            if sessions.is_empty() {
                push(&menu, "No background sessions", TrayCommand::Show, false);
            } else {
                for s in sessions {
                    push(&menu, &session_label(s), TrayCommand::OpenChat(s.id), true);
                    push(
                        &menu,
                        &format!("  stop — {}", s.title),
                        TrayCommand::StopChat(s.id),
                        true,
                    );
                }
            }
            let _ = menu.append(&PredefinedMenuItem::separator());
            push(&menu, "Quit", TrayCommand::Quit, true);
            tray.set_menu(Some(Box::new(menu)));
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Menu ids are the only payload the MenuEvent handler receives;
        /// every command must survive the encode → decode round trip,
        /// and unknown/placeholder ids must decode to None.
        #[test]
        fn menu_ids_round_trip() {
            for cmd in [
                TrayCommand::Show,
                TrayCommand::Quit,
                TrayCommand::OpenChat(7),
                TrayCommand::StopChat(4242),
            ] {
                assert_eq!(decode(&encode(cmd)), Some(cmd), "{cmd:?}");
            }
            assert_eq!(decode("no background sessions"), None);
            assert_eq!(decode("open:not-a-number"), None);
            assert_eq!(decode(""), None);
        }
    }
}

#[cfg(target_os = "windows")]
struct TrayInner {
    backend: Mutex<imp::Backend>,
    sessions: Arc<Mutex<Vec<TraySession>>>,
}

#[cfg(target_os = "windows")]
impl TrayInner {
    fn new(
        tx: &mpsc::Sender<TrayCommand>,
        ctx: &egui::Context,
        sessions: &Arc<Mutex<Vec<TraySession>>>,
        status: &Arc<Mutex<TrayStatus>>,
    ) -> Self {
        // The context is consumed by Backend::new (it installs the event
        // handlers); icon clicks and menu picks arrive as TrayCommands
        // on the channel.
        let backend = imp::Backend::new(tx, status, ctx);
        TrayInner {
            backend: Mutex::new(backend),
            sessions: Arc::clone(sessions),
        }
    }

    fn refresh(&self) {
        let sessions = self.sessions.lock().expect("tray session lock").clone();
        self.backend
            .lock()
            .expect("tray backend lock")
            .refresh(&sessions);
    }

    fn poll(&self) -> Vec<TrayCommand> {
        // Icon clicks and menu picks are forwarded onto the mpsc channel
        // by the event handlers; Tray::poll drains it.
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Fallback: no tray backend on this platform (yet)
// ---------------------------------------------------------------------------
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
struct TrayInner;

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
impl TrayInner {
    fn new(
        _tx: &mpsc::Sender<TrayCommand>,
        _ctx: &egui::Context,
        _sessions: &Arc<Mutex<Vec<TraySession>>>,
        status: &Arc<Mutex<TrayStatus>>,
    ) -> Self {
        *status.lock().expect("tray status lock") =
            TrayStatus::Unavailable("no tray backend on this platform yet".into());
        TrayInner
    }

    fn refresh(&self) {}

    fn poll(&self) -> Vec<TrayCommand> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_pixels_paint_a_live_dot_on_transparent_corners() {
        let px = icon_pixels(32);
        assert_eq!(px.len(), 32 * 32);
        // Fully transparent at the sharp corners outside the rounded rect.
        assert_eq!(px[0], (0, 0, 0, 0));
        assert_eq!(px[31], (0, 0, 0, 0));
        // Center pixel is the opaque amber dot.
        let center = px[16 * 32 + 16];
        assert_eq!(center.0, 255);
        assert_eq!((center.1, center.2, center.3), (245, 158, 11));
        // Edges are opaque dark slate.
        let mid_left = px[16 * 32 + 2];
        assert_eq!(mid_left, (255, 37, 38, 48));
    }

    #[test]
    fn session_labels_match_tab_bar_glyphs() {
        assert_eq!(
            session_label(&TraySession {
                id: 1,
                title: "live · one".into(),
                running: true
            }),
            "● live · one"
        );
        assert_eq!(
            session_label(&TraySession {
                id: 2,
                title: "live · two".into(),
                running: false
            }),
            "○ live · two"
        );
    }
}
