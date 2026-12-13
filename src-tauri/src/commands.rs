pub mod autostart;

use tauri::State;
use tracing::info;

use crate::core::icons::get_icons_path;
use crate::database::DbState;
use crate::shared::structs::{GroupedEntry, IconEntry};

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

/// Returns icons for apps active in `[start_time, end_time)` (epoch ms).
/// Callers compute the range from *local* day boundaries (correct across
/// time zones and DST) and pass plain epoch milliseconds; the backend never
/// derives calendar days itself.
#[tauri::command]
pub async fn get_icons(
    db: State<'_, DbState>,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<IconEntry>, String> {
    info!("Fetching icons for range {start_time}..{end_time}");

    let grouped = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_grouped_entry("process_path", start_time, end_time)
        .map_err(|e| format!("Error fetching grouped data: {e}"))?;

    info!("Found {} apps", grouped.len());

    let icons = get_icons_path(&grouped, &db);

    Ok(icons)
}
