//! AIG — a native GUI frontend for claude-cli.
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

fn main() -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("AIG — claude code GUI")
            .with_icon(app_icon::icon_data()),
        ..Default::default()
    };

    eframe::run_native(
        "AIG",
        options,
        Box::new(|cc| Ok(Box::new(app::AigApp::new(cc)))),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(())
}
