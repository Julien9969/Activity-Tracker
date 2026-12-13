pub mod autostart;

use tauri::State;
use tracing::info;

use crate::core::export::{entries_from_json, entries_to_csv, entries_to_json};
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
    // Roadmap item 13: a retention change is enforced immediately, so the
    // new period applies without waiting for a restart. Purge failures are
    // logged, never fail the command — the document is already persisted
    // and the caller round-trips it, so erroring here would trigger a UI
    // rollback for a save that actually succeeded.
    db.purge_if_retention_configured(&settings);
    db.get_settings()
        .map_err(|e| format!("Error fetching settings: {e}"))
}

/// Deletes every recorded activity row (roadmap item 12, "everything"
/// mode). Returns the number of deleted rows. The UI is required to ask for
/// an explicit confirmation before invoking this command.
#[tauri::command]
pub async fn delete_all_entries(db: State<'_, DbState>) -> Result<usize, String> {
    let db = db.lock().map_err(|e| format!("Database lock error: {e}"))?;
    db.delete_all_entries()
        .map_err(|e| format!("Error deleting all entries: {e}"))
}

/// Deletes the activity rows whose session starts within
/// `[start_time_ms, end_time_ms)` (epoch milliseconds; empty or inverted
/// ranges delete nothing). Returns the number of deleted rows. The UI is
/// required to ask for an explicit confirmation before invoking it.
#[tauri::command]
pub async fn delete_entries_between(
    db: State<'_, DbState>,
    start_time_ms: i64,
    end_time_ms: i64,
) -> Result<usize, String> {
    let db = db.lock().map_err(|e| format!("Database lock error: {e}"))?;
    db.delete_entries_between(start_time_ms, end_time_ms)
        .map_err(|e| format!("Error deleting entries in range: {e}"))
}

/// Deletes every activity row recorded for exactly one app name (an empty
/// name deletes nothing). Returns the number of deleted rows. The UI is
/// required to ask for an explicit confirmation before invoking it.
#[tauri::command]
pub async fn delete_entries_for_app(
    db: State<'_, DbState>,
    app_name: String,
) -> Result<usize, String> {
    let db = db.lock().map_err(|e| format!("Database lock error: {e}"))?;
    db.delete_entries_for_app(&app_name)
        .map_err(|e| format!("Error deleting entries for app: {e}"))
}

/// Roadmap item 14: exports every recorded row as CSV to `path` (the file
/// the user picked in the native save dialog). Rows are serialized in memory
/// first, so a serialization problem can never leave a half-written file,
/// and the database lock is released before touching the file system.
/// Returns the number of rows written.
#[tauri::command]
pub async fn export_activity_csv(db: State<'_, DbState>, path: String) -> Result<usize, String> {
    let entries = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .all_entries()
        .map_err(|e| format!("Error reading entries for export: {e}"))?;
    let csv = entries_to_csv(&entries);

    std::fs::write(&path, csv).map_err(|e| format!("Error writing CSV file: {e}"))?;
    info!("Exported {} activity rows to {path}", entries.len());
    Ok(entries.len())
}

/// Same as [`export_activity_csv`] but as pretty-printed JSON.
#[tauri::command]
pub async fn export_activity_json(db: State<'_, DbState>, path: String) -> Result<usize, String> {
    let entries = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .all_entries()
        .map_err(|e| format!("Error reading entries for export: {e}"))?;
    let json = entries_to_json(&entries);

    std::fs::write(&path, json).map_err(|e| format!("Error writing JSON file: {e}"))?;
    info!("Exported {} activity rows to {path}", entries.len());
    Ok(entries.len())
}

/// Roadmap item 15: copies the live database file to `dest`. The write-ahead
/// log is checkpointed first (see `Database::backup_to`), so the copy holds
/// every committed row.
#[tauri::command]
pub async fn backup_database(db: State<'_, DbState>, dest: String) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .backup_to(std::path::Path::new(&dest))
        .map_err(|e| format!("Error creating database backup: {e}"))
}

/// Roadmap item 15: replaces the live database with the backup file at
/// `src` and reopens it, so the app continues on the restored data.
#[tauri::command]
pub async fn restore_database(db: State<'_, DbState>, src: String) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .restore_from(std::path::Path::new(&src))
        .map_err(|e| format!("Error restoring database backup: {e}"))
}

/// Roadmap item 15: imports a JSON export (the format written by
/// `export_activity_json`) into the live database. Returns the number of
/// imported rows. The file is read and parsed *before* the database lock is
/// taken, so a missing or malformed file can never touch the database.
#[tauri::command]
pub async fn import_activity_json(db: State<'_, DbState>, path: String) -> Result<usize, String> {
    let text =
        std::fs::read_to_string(&path).map_err(|e| format!("Error reading JSON export: {e}"))?;
    let entries = entries_from_json(&text)?;

    let count = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .insert_entries(&entries)
        .map_err(|e| format!("Error importing JSON export: {e}"))?;
    info!("Imported {count} activity rows from {path}");
    Ok(count)
}
