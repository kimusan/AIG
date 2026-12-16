//! AIG — a native GUI frontend for claude-cli and opencode (dual
//! backend).
//!
//! Phase 1 scope: session browser (project-grouped), read-only session
//! viewer with markdown/code rendering, ecosystem inspector, themes.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")] // hide console on windows release

mod annotation_store;
mod app;
mod app_config;
mod app_icon;
mod autocomplete;
mod chat;
mod chat_ui;
mod dashboard;
mod flag_store;
mod fold_store;
mod i18n;
mod input_history;
mod opencode_ui;
mod palette;
mod prefs;
mod search_worker;
mod sidebar;
mod state;
mod tray;
mod update;
mod watcher;

/// Wayland's windowing protocol cannot hide a window (winit's
/// `set_visible` is a no-op there), so close-to-tray works by letting
/// the window close for real and keeping the process alive, tray-only.
/// This loop re-creates the window around the stashed app when the
/// tray says Show; on X11 and Windows the window is merely hidden
/// inside eframe, `run_native` returns exactly once, and the loop body
/// never repeats.
fn main() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title(format!(
                "AIG — claude & opencode GUI v{}",
                env!("CARGO_PKG_VERSION")
            ))
            .with_icon(app_icon::icon_data()),
        ..Default::default()
    };

    loop {
        eframe::run_native(
            "AIG",
            options.clone(),
            Box::new(|cc| {
                Ok(match app::take_stashed_app() {
                    Some(mut stashed) => {
                        stashed.reattach(cc);
                        Box::new(stashed)
                    }
                    None => Box::new(app::AigApp::new(cc)),
                })
            }),
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;

        // A real quit leaves nothing stashed — done.
        let Some(mut app) = app::take_stashed_app() else {
            return Ok(());
        };

        // Tray-only life (Wayland close-to-tray): tick state without a
        // window until the tray brings the window back or quits.
        loop {
            app.headless_tick();
            match app.tray_wait(std::time::Duration::from_millis(250)) {
                Some(tray::TrayCommand::Quit) => {
                    app.quit_from_tray();
                    return Ok(());
                }
                // Stopping a background session is pure state — no
                // window needs to be resurrected for it.
                Some(tray::TrayCommand::StopChat(id)) => app.stop_chat_from_tray(id),
                // Show / Toggle / OpenChat need the window: park the
                // app for the next run_native and let its first frame
                // replay the command.
                Some(cmd) => {
                    app.enqueue_tray_command(cmd);
                    app::stash_app(app);
                    break;
                }
                // Timeout: keep waiting while the tray lives. Without
                // it there is no way back into the app — don't zombie.
                None if !app.tray_alive() => {
                    app.quit_from_tray();
                    return Ok(());
                }
                None => {}
            }
        }
    }
}
