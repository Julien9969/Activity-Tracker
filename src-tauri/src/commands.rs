pub mod autostart;

use tauri::State;
use tracing::info;

use crate::core::icons::get_icons_path;
use crate::database::DbState;
use crate::shared::structs::{GroupedEntry, IconEntry, Settings};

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

/// Returns the persisted application settings. A database that never saved
/// settings gets the defaults; a corrupt stored document is an error, never
/// a silent reset.
#[tauri::command]
pub async fn get_settings(db: State<'_, DbState>) -> Result<Settings, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_settings()
        .map_err(|e| format!("Error fetching settings: {e}"))
}

/// Saves the settings and returns the persisted document, so callers can
/// round-trip exactly what the backend stored.
#[tauri::command]
pub async fn set_settings(db: State<'_, DbState>, settings: Settings) -> Result<Settings, String> {
    let db = db.lock().map_err(|e| format!("Database lock error: {e}"))?;
    db.set_settings(&settings)
        .map_err(|e| format!("Error saving settings: {e}"))?;
    db.get_settings()
        .map_err(|e| format!("Error fetching settings: {e}"))
}
