use crate::database::DbState;
use crate::shared::structs::ActivityEntry;
use active_win_pos_rs::{get_active_window, ActiveWindow};
use chrono::Utc;
use system_idle_time::get_idle_time;
use tokio::time::{interval, Duration};
use tracing::{debug, error, info, trace};

use tauri::{AppHandle, Emitter, EventTarget, Manager};

use super::audio::get_audio_playing_apps;

pub fn send_status(app: &AppHandle, status_update: ActivityEntry) {
    app.emit_filter("status-update", status_update, |target| match target {
        EventTarget::WebviewWindow { label } => label == "main",
        _ => false,
    })
    .unwrap();
}

pub async fn run_collector(app: AppHandle) {
    let db = app.state::<DbState>();
    let mut ticker = interval(Duration::from_secs(5));

    loop {
        ticker.tick().await;

        let Some(is_idle) = is_user_idle() else {
            continue;
        };
        let Some(window_infos) = get_active_window_infos() else {
            continue;
        };
        let audio_playing_apps = get_audio_playing_apps();

        let is_audio_playing = audio_playing_apps.contains(
            &window_infos
                .process_path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
        );
        debug!(
            "Audio playing {} : {:?}",
            audio_playing_apps.len(),
            audio_playing_apps
        );

        // Scoped so the mutex guard is released before the match arms lock again.
        let latest = db.lock().unwrap().get_latest_entry();
        let entry = match latest {
            Ok(Some(mut entry))
                if entry.app_name == window_infos.app_name
                    && entry.is_idle == is_idle
                    && entry.is_audio_playing == is_audio_playing =>
            {
                entry.end_time = Utc::now();
                if let Err(e) = db.lock().unwrap().update_latest_entry(&entry) {
                    error!("Error updating latest entry: {}", e);
                }
                info!("Updated latest entry: {}", entry);
                entry
            }
            Ok(_) => {
                let entry = ActivityEntry {
                    start_time: Utc::now(),
                    end_time: Utc::now(),
                    title: window_infos.title,
                    process_path: window_infos.process_path,
                    app_name: window_infos.app_name,
                    is_idle,
                    is_audio_playing,
                };
                if let Err(e) = db.lock().unwrap().insert_activity_entry(&entry) {
                    error!("Error inserting activity entry: {}", e);
                    continue;
                }
                info!("Inserted new entry: {}", entry);
                entry
            }
            Err(e) => {
                error!("Error getting latest entry: {}", e);
                continue;
            }
        };

        send_status(&app, entry);
    }
}

fn get_active_window_infos() -> Option<ActiveWindow> {
    match get_active_window() {
        Ok(active_window) => {
            trace!("active window: {:#?}", active_window);
            Some(active_window)
        }
        Err(()) => {
            error!("error occurred while getting the active window");
            None
        }
    }
}

fn is_user_idle() -> Option<bool> {
    match get_idle_time() {
        Ok(idle_time) => {
            trace!("Idle time: {} ms", idle_time.as_millis());
            Some(idle_time.as_secs() > 10) // TODO make this threshold configurable
        }
        Err(e) => {
            error!("Error getting idle time: {}", e);
            None
        }
    }
}
