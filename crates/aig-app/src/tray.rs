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
//! (Show / Quit / Open / Stop) back, mirroring the search-worker pattern.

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
    /// Left-click on the icon / "Show AIG": un-hide and focus the window.
    Show,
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
    /// serves it).
    pub fn start() -> Self {
        let (tx, commands_rx) = mpsc::channel();
        let sessions = Arc::new(Mutex::new(Vec::new()));
        let status = Arc::new(Mutex::new(TrayStatus::Starting));
        let inner = TrayInner::new(&tx, &sessions, &status);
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

    /// Current availability (Preferences row).
    pub fn status(&self) -> TrayStatus {
        self.status.lock().expect("tray status lock").clone()
    }
}

impl Default for Tray {
    fn default() -> Self {
        Self::start()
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
                    "claude code sessions".into()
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

        /// Left click: show the main window.
        fn activate(&mut self, _x: i32, _y: i32) {
            let _ = self.commands.send(TrayCommand::Show);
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
        menu_ids: Vec<(String, TrayCommand)>,
        last_sessions: Vec<TraySession>,
    }

    fn encode(cmd: TrayCommand) -> String {
        match cmd {
            TrayCommand::Show => "show".into(),
            TrayCommand::Quit => "quit".into(),
            TrayCommand::OpenChat(id) => format!("open:{id}"),
            TrayCommand::StopChat(id) => format!("stop:{id}"),
        }
    }

    impl Backend {
        pub fn new(status: &Arc<Mutex<TrayStatus>>) -> Self {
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
                    .with_tooltip("AIG — claude code sessions")
                    .build()
                {
                    Ok(tray) => {
                        *status.lock().expect("tray status lock") = TrayStatus::Active;
                        Backend {
                            tray: Some(tray),
                            menu_ids: Vec::new(),
                            last_sessions: Vec::new(),
                        }
                    }
                    Err(e) => {
                        *status.lock().expect("tray status lock") =
                            TrayStatus::Unavailable(e.to_string());
                        Backend {
                            tray: None,
                            menu_ids: Vec::new(),
                            last_sessions: Vec::new(),
                        }
                    }
                },
                Err(e) => {
                    *status.lock().expect("tray status lock") = TrayStatus::Unavailable(e);
                    Backend {
                        tray: None,
                        menu_ids: Vec::new(),
                        last_sessions: Vec::new(),
                    }
                }
            }
        }

        /// Rebuild the context menu from the session snapshot.
        pub fn refresh(&mut self, sessions: &[TraySession]) {
            let Some(tray) = &self.tray else {
                return;
            };
            self.last_sessions = sessions.to_vec();
            let mut menu_ids = Vec::new();
            let menu = Menu::new();
            let mut push = |menu: &Menu, label: &str, cmd: TrayCommand, enabled: bool| {
                let id = encode(cmd);
                let item = MenuItem::with_id(MenuId::new(id.clone()), label, enabled, None);
                let _ = menu.append(&item);
                menu_ids.push((id, cmd));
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
            self.menu_ids = menu_ids;
            tray.set_menu(Some(Box::new(menu)));
        }

        pub fn poll(&mut self) -> Vec<TrayCommand> {
            let mut out = Vec::new();
            // Menu picks.
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if let Some((_, cmd)) = self.menu_ids.iter().find(|(id, _)| *id == ev.id.0) {
                    out.push(*cmd);
                }
            }
            // Icon clicks: left / double click shows the window.
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                match ev {
                    TrayIconEvent::Click { button, .. }
                        if button == tray_icon::MouseButton::Left =>
                    {
                        out.push(TrayCommand::Show)
                    }
                    TrayIconEvent::DoubleClick { button, .. }
                        if button == tray_icon::MouseButton::Left =>
                    {
                        out.push(TrayCommand::Show)
                    }
                    _ => {}
                }
            }
            out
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
        _tx: &mpsc::Sender<TrayCommand>,
        sessions: &Arc<Mutex<Vec<TraySession>>>,
        status: &Arc<Mutex<TrayStatus>>,
    ) -> Self {
        let backend = imp::Backend::new(status);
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
        self.backend.lock().expect("tray backend lock").poll()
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
