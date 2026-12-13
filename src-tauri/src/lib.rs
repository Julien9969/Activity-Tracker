mod commands;
mod core;
mod database;
mod shared;
mod tracing_init;

use crate::commands::autostart::{get_autostart_status, set_autostart};
use crate::commands::{get_grouped_data, get_icons, get_settings, set_settings};
use crate::core::collector::run_collector;
use crate::database as db;
use crate::shared::paths;
use crate::tracing_init::init_tracing;
use std::error::Error;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager, WindowEvent,
};
use tauri_plugin_autostart::MacosLauncher;
use tracing::info;

#[tauri::command]
fn greet(name: &str) -> String {
    format!("Hello, {name}! You've been greeted from Rust!")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let _guard = init_tracing();

    tauri::Builder::default()
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // A second launch was attempted: focus the running instance
            // instead, so exactly one process ever runs a collector and
            // writes to the database.
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .invoke_handler(tauri::generate_handler![
            greet,
            get_grouped_data,
            set_autostart,
            get_autostart_status,
            get_icons,
            get_settings,
            set_settings
        ])
        .setup(|app| {
            let db_path = paths::database_path(Some(app.handle()));
            let database = db::Database::open(&db_path)?;
            app.manage(std::sync::Mutex::new(database));
            info!("Database ready at {}", db_path.display());

            if launched_from_autostart() {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.minimize();
                    let _ = window.hide();
                    info!("Autostart launch detected; window minimized to tray.");
                }
            }

            // Start the collector in a background task
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                run_collector(handle).await;
            });

            // Build the system tray menu and event handlers
            build_system_tray(app)?;

            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                //? TODO dialog or options
                api.prevent_close();
                let _ = window.hide();
            }
            WindowEvent::Resized(size) => {
                if size.width == 0 && size.height == 0 {
                    // let _ = window.hide();
                }
            }
            _ => {}
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

fn launched_from_autostart() -> bool {
    std::env::args().any(|arg| arg == "--autostart")
}

fn build_system_tray(app: &mut tauri::App) -> Result<(), Box<dyn Error + 'static>> {
    let show_item = MenuItem::with_id(app, "show", "Show", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .tooltip("Activity Tracker")
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
        })
        .build(app)?;
    Ok(())
}
