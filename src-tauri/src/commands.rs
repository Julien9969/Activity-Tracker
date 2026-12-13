pub mod autostart;

use chrono::{DateTime, Timelike, Utc};
use tauri::State;
use tracing::info;

use crate::core::icons::get_icons_path;
use crate::database::DbState;
use crate::shared::structs::{GroupedEntry, IconEntry};

const SECONDS_PER_DAY: i64 = 86_400;

#[tauri::command]
pub async fn get_grouped_data(
    db: State<'_, DbState>,
    group_by: String,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<GroupedEntry>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_grouped_entry(&group_by, start_time, end_time)
        .map_err(|e| format!("Error fetching grouped data: {e}"))
}

#[tauri::command]
pub async fn get_icons(
    db: State<'_, DbState>,
    date: DateTime<Utc>,
) -> Result<Vec<IconEntry>, String> {
    info!("Fetching icons for date: {}", date);

    let secs = date.time().num_seconds_from_midnight() as i64;
    let start_time = (date.timestamp() - secs) * 1000; // Start of the day in milliseconds
    let end_time = start_time + SECONDS_PER_DAY * 1000 - 1; // 24h - 1ms

    let grouped = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_grouped_entry("process_path", start_time, end_time)
        .map_err(|e| format!("Error fetching grouped data: {e}"))?;

    info!("Found {} apps", grouped.len());

    let icons = get_icons_path(&grouped, &db);

    Ok(icons)
}
