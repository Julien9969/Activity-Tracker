pub mod autostart;

use tauri::State;
use tracing::info;

use crate::core::export::{entries_from_json, entries_to_csv, entries_to_json};
use crate::core::icons::get_icons_path;
use crate::database::DbState;
use crate::shared::structs::{CategorizationRule, Category, GroupedEntry, IconEntry, Settings};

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

/// Roadmap item 16: all categories in id order.
#[tauri::command]
pub async fn get_categories(db: State<'_, DbState>) -> Result<Vec<Category>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_categories()
        .map_err(|e| format!("Error loading categories: {e}"))
}

/// Roadmap items 16 and 18: creates a category with the given name, display
/// colour and productivity level (`productive` / `neutral` / `distracting`).
/// Fails if the name is already used by another category or the level is
/// unknown.
#[tauri::command]
pub async fn create_category(
    db: State<'_, DbState>,
    name: String,
    color: String,
    productivity_level: String,
) -> Result<Category, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .create_category(&name, &color, &productivity_level)
        .map_err(|e| format!("Error creating category: {e}"))
}

/// Roadmap items 16 and 18: renames a category, changes its colour and
/// sets its productivity level.
#[tauri::command]
pub async fn update_category(
    db: State<'_, DbState>,
    id: i64,
    name: String,
    color: String,
    productivity_level: String,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .update_category(id, &name, &color, &productivity_level)
        .map_err(|e| category_error(id, "updating", e))
}

/// Roadmap item 16: deletes a category. Activity entries are not removed;
/// rows that referenced it simply lose the link (`category_id = NULL`), and
/// categorization rules routing to it are deleted with it (item 17).
#[tauri::command]
pub async fn delete_category(db: State<'_, DbState>, id: i64) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .delete_category(id)
        .map_err(|e| category_error(id, "deleting", e))
}

/// Maps a category CRUD error to a readable message. A missing id must not
/// surface as a bare "Query returned no rows"; duplicate names are already
/// friendly errors produced by the database layer's pre-checks.
fn category_error(id: i64, action: &str, e: Box<dyn std::error::Error>) -> String {
    let is_no_rows = e
        .downcast_ref::<duckdb::Error>()
        .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows));
    if is_no_rows {
        format!("Category {id} does not exist")
    } else {
        format!("Error {action} category: {e}")
    }
}

/// Roadmap item 17: all categorization rules in matching order (lowest
/// priority first, ties by id).
#[tauri::command]
pub async fn get_categorization_rules(
    db: State<'_, DbState>,
) -> Result<Vec<CategorizationRule>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_categorization_rules()
        .map_err(|e| format!("Error loading categorization rules: {e}"))
}

/// Roadmap item 17: creates a categorization rule. Fails when every pattern
/// is blank or when the target category does not exist.
#[tauri::command]
pub async fn create_categorization_rule(
    db: State<'_, DbState>,
    priority: i32,
    app_pattern: String,
    process_pattern: String,
    title_pattern: String,
    category_id: i64,
) -> Result<CategorizationRule, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .create_categorization_rule(
            priority,
            &app_pattern,
            &process_pattern,
            &title_pattern,
            category_id,
        )
        .map_err(|e| format!("Error creating rule: {e}"))
}

/// Roadmap item 17: updates a categorization rule in place.
#[tauri::command]
pub async fn update_categorization_rule(
    db: State<'_, DbState>,
    id: i64,
    priority: i32,
    app_pattern: String,
    process_pattern: String,
    title_pattern: String,
    category_id: i64,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .update_categorization_rule(
            id,
            priority,
            &app_pattern,
            &process_pattern,
            &title_pattern,
            category_id,
        )
        .map_err(|e| rule_error(id, "updating", e))
}

/// Roadmap item 17: deletes a categorization rule. Entries keep the
/// category the rule already gave them.
#[tauri::command]
pub async fn delete_categorization_rule(db: State<'_, DbState>, id: i64) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .delete_categorization_rule(id)
        .map_err(|e| rule_error(id, "deleting", e))
}

/// Roadmap item 17: applies the rules to every existing activity row.
/// Returns the number of rows whose category changed. Idempotent.
#[tauri::command]
pub async fn backfill_categorization(db: State<'_, DbState>) -> Result<usize, String> {
    let changed = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .backfill_categorization()
        .map_err(|e| format!("Error backfilling categories: {e}"))?;
    info!("Backfill changed {changed} rows");
    Ok(changed)
}

/// Maps a rule CRUD error to a readable message — same shape as
/// [`category_error`]: a missing id must not surface as a bare "Query
/// returned no rows"; invalid rules are already friendly errors produced by
/// the database layer's validation.
fn rule_error(id: i64, action: &str, e: Box<dyn std::error::Error>) -> String {
    let is_no_rows = e
        .downcast_ref::<duckdb::Error>()
        .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows));
    if is_no_rows {
        format!("Rule {id} does not exist")
    } else {
        format!("Error {action} rule: {e}")
    }
}
