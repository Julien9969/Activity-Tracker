mod commands;
mod core;
mod database;
mod shared;
mod tracing_init;

use crate::commands::autostart::{get_autostart_status, set_autostart};
use crate::commands::{
    backfill_categorization, backup_database, create_categorization_rule, create_category,
    create_goal, create_manual_entry, create_project, create_tag, delete_all_entries,
    delete_categorization_rule, delete_category, delete_entries_between, delete_entries_for_app,
    delete_goal, delete_project, delete_tag, export_activity_csv, export_activity_json,
    export_weekly_report_csv, export_weekly_report_json, get_all_entry_ids, get_app_sessions,
    get_categories, get_categorization_rules, get_category_projects, get_category_sessions,
    get_category_tags, get_current_activity, get_daily_totals, get_dashboard_summary,
    get_entries_for_tag, get_entry_projects, get_entry_tags, get_goal_history, get_goal_progress,
    get_goal_streaks, get_goals, get_grouped_data, get_icons, get_projects, get_settings, get_tags,
    get_timeline_sessions, get_trends_sessions, get_weekly_report, import_activity_json,
    restore_database, search_activity, set_category_projects, set_category_tags,
    set_entry_projects, set_entry_tags, set_settings, update_categorization_rule, update_category,
    update_entry, update_goal, update_project, update_tag,
};
use crate::core::collector::run_collector;
use crate::core::pause::PauseState;
use crate::database as db;
use crate::shared::paths;
use crate::tracing_init::init_tracing;
use chrono::Utc;
use std::error::Error;
use std::time::Duration;
use tauri::{
    menu::{Menu, MenuItem, Submenu},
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
        // Roadmap item 14: the native save dialog that chooses the export
        // file path. Only `dialog:allow-save` is granted (capabilities).
        .plugin(tauri_plugin_dialog::init())
        // Roadmap item 34: native goal notifications, shown from the
        // collector task via the Rust-side path — permissions gate the
        // JS IPC only, so no capability entry is needed.
        .plugin(tauri_plugin_notification::init())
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
            get_dashboard_summary,
            get_daily_totals,
            get_weekly_report,
            get_timeline_sessions,
            get_trends_sessions,
            get_app_sessions,
            get_category_sessions,
            search_activity,
            set_autostart,
            get_autostart_status,
            get_icons,
            get_settings,
            set_settings,
            delete_all_entries,
            delete_entries_between,
            delete_entries_for_app,
            create_manual_entry,
            update_entry,
            export_activity_csv,
            export_activity_json,
            export_weekly_report_csv,
            export_weekly_report_json,
            backup_database,
            restore_database,
            import_activity_json,
            get_categories,
            create_category,
            update_category,
            delete_category,
            get_categorization_rules,
            create_categorization_rule,
            update_categorization_rule,
            delete_categorization_rule,
            backfill_categorization,
            get_goals,
            create_goal,
            update_goal,
            delete_goal,
            get_goal_progress,
            get_goal_history,
            get_goal_streaks,
            get_projects,
            create_project,
            update_project,
            delete_project,
            get_tags,
            create_tag,
            update_tag,
            delete_tag,
            get_entry_projects,
            set_entry_projects,
            get_entry_tags,
            set_entry_tags,
            get_category_projects,
            set_category_projects,
            get_category_tags,
            set_category_tags,
            get_entries_for_tag,
            get_all_entry_ids,
            get_current_activity
        ])
        .setup(|app| {
            let db_path = paths::database_path(Some(app.handle()));
            let database = db::Database::open(&db_path)?;
            app.manage(std::sync::Mutex::new(database));
            info!("Database ready at {}", db_path.display());

            // Roadmap item 9: pause/snooze state shared by the tray menu
            // and the collector loop. In-memory on purpose — restarting
            // the app resumes recording.
            app.manage(PauseState::default());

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
    // Roadmap item 9: pause/resume mirror the shared PauseState. Their
    // enabled states are synced after every menu action and every tray
    // event, so a snooze that expired in the meantime is reflected the
    // next time the user touches the tray.
    let pause_item = MenuItem::with_id(app, "pause", "Pause recording", true, None::<&str>)?;
    let resume_item = MenuItem::with_id(app, "resume", "Resume recording", false, None::<&str>)?;

    // Snooze = pause for a preset duration; the ids carry the minutes so
    // one handler arm covers every preset.
    let snooze_15 = MenuItem::with_id(app, "snooze_15", "15 minutes", true, None::<&str>)?;
    let snooze_30 = MenuItem::with_id(app, "snooze_30", "30 minutes", true, None::<&str>)?;
    let snooze_60 = MenuItem::with_id(app, "snooze_60", "1 hour", true, None::<&str>)?;
    let snooze_120 = MenuItem::with_id(app, "snooze_120", "2 hours", true, None::<&str>)?;
    let snooze_menu = Submenu::new(app, "Snooze", true)?;
    snooze_menu.append_items(&[&snooze_15, &snooze_30, &snooze_60, &snooze_120])?;

    let quit_item = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &show_item,
            &pause_item,
            &resume_item,
            &snooze_menu,
            &quit_item,
        ],
    )?;

    // The event closures need their own handles: tauri 2's menu wrappers
    // are Clone + Send + Sync (verified against the crate source), so
    // cloning the items into the closures is safe.
    let menu_pause_item = pause_item.clone();
    let menu_resume_item = resume_item.clone();
    let click_pause_item = pause_item;
    let click_resume_item = resume_item;

    TrayIconBuilder::new()
        .icon(app.default_window_icon().unwrap().clone())
        .menu(&menu)
        .tooltip("Activity Tracker")
        .on_menu_event(move |app, event| {
            let pause_state = app.state::<PauseState>();
            match event.id.as_ref() {
                "show" => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                "pause" => {
                    pause_state.pause();
                    info!("Recording paused from the tray");
                }
                "resume" => {
                    pause_state.resume();
                    info!("Recording resumed from the tray");
                }
                id if id.starts_with("snooze_") => {
                    if let Ok(minutes) = id.trim_start_matches("snooze_").parse::<u64>() {
                        if minutes > 0 {
                            pause_state.snooze(
                                Duration::from_secs(minutes * 60),
                                Utc::now().timestamp_millis(),
                            );
                            info!("Recording snoozed for {minutes} minutes");
                        }
                    }
                }
                "quit" => {
                    app.exit(0);
                }
                _ => {}
            }
            sync_pause_items(
                pause_state.is_paused(Utc::now().timestamp_millis()),
                &menu_pause_item,
                &menu_resume_item,
            );
        })
        .on_tray_icon_event(move |tray, event| {
            // Sync the enabled states on every tray event: a snooze may
            // have expired since the last interaction.
            let pause_state = tray.app_handle().state::<PauseState>();
            sync_pause_items(
                pause_state.is_paused(Utc::now().timestamp_millis()),
                &click_pause_item,
                &click_resume_item,
            );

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

/// Mirrors the current pause state into the tray's pause/resume enabled
/// states (roadmap item 9).
fn sync_pause_items<R: tauri::Runtime>(
    paused: bool,
    pause_item: &MenuItem<R>,
    resume_item: &MenuItem<R>,
) {
    let _ = pause_item.set_enabled(!paused);
    let _ = resume_item.set_enabled(paused);
}
