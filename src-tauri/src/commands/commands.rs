use chrono::{DateTime, Utc, Timelike};
use tracing::{debug, info, warn};

use crate::database::database;
use crate::core::icons::get_icons_path;
use crate::shared::structs::{GroupedEntry, IconEntry};

const SECONDS_PER_DAY: i64 = 86_400;

#[tauri::command]
pub async fn get_grouped_data(
    group_by: String,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<GroupedEntry>, String> {
    match database::get_grouped_entry(group_by, start_time, end_time) {
        Ok(entries) => Ok(entries),
        Err(e) => Err(format!("Error fetching grouped data: {}", e)),
    }
}

#[tauri::command]
pub async fn get_icons(date: DateTime<Utc>) -> Result<Vec<IconEntry>, String> {
    info!("Fetching icons for date: {}", date);

    let secs = date.time().num_seconds_from_midnight() as i64;
    let start_time = (date.timestamp() - secs) * 1000; // Start of the day in milliseconds
    let end_time = start_time + SECONDS_PER_DAY * 1000 - 1; // 24h - 1ms

    let grouped = database::get_grouped_entry("process_path".to_string(), start_time, end_time)
        .map_err(|e| format!("Error fetching grouped data: {}", e))?;

    info!("Found {} apps", grouped.len());

    let icons: Vec<IconEntry> = get_icons_path(&grouped);

    Ok(icons)
}
