pub mod autostart;

use chrono::{DateTime, Utc};
use tauri::State;
use tracing::info;

use crate::core::export::{
    entries_from_json, entries_to_csv, entries_to_json, weekly_report_to_csv, weekly_report_to_json,
};
use crate::core::icons::get_icons_path;
use crate::database::DbState;
use crate::shared::structs::{
    ActivityEntry, CategorizationRule, Category, CurrentActivity, DailyTotal, DashboardSummary,
    Goal, GoalHistoryPoint, GoalProgress, GoalStreak, GroupedEntry, IconEntry, Project, Settings,
    Tag, TimelineSession, TrendSession, WeeklyReport,
};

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

/// Roadmap item 23: everything the dashboard shows for one range — the
/// total/active/idle split of all recorded time, the previous period of the
/// same length, and the top apps and categories. Callers compute the range
/// from *local* day boundaries and pass epoch milliseconds, like
/// [`get_grouped_data`]; the backend never derives calendar days itself.
#[tauri::command]
pub async fn get_dashboard_summary(
    db: State<'_, DbState>,
    start_time: i64,
    end_time: i64,
) -> Result<DashboardSummary, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_dashboard_summary(start_time, end_time)
        .map_err(|e| format!("Error fetching dashboard summary: {e}"))
}

/// Roadmap item 25: the per-day recorded totals behind the dashboard's
/// calendar card. `day_starts` holds the local midnight of every day to
/// report on and `end_ms` the exclusive end of the last one (the start of
/// the next month); the backend never derives calendar days itself, exactly
/// like [`get_grouped_data`]. Every requested day appears in the result,
/// days without activity carrying `total_ms == 0`.
#[tauri::command]
pub async fn get_daily_totals(
    db: State<'_, DbState>,
    day_starts: Vec<i64>,
    end_ms: i64,
) -> Result<Vec<DailyTotal>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_daily_totals(&day_starts, end_ms)
        .map_err(|e| format!("Error fetching daily totals: {e}"))
}

/// Roadmap item 30: the whole weekly report for the window
/// `[day_starts[0], end_ms)` — the total/active/idle split of all recorded
/// time, the previous week's total, the per-day totals and the tracked-time
/// top apps and categories, composed from the same primitives as the
/// dashboard. The caller passes the window it is viewing (its local
/// midnights), like every other calendar-aware command; the backend never
/// derives calendar days itself.
#[tauri::command]
pub async fn get_weekly_report(
    db: State<'_, DbState>,
    day_starts: Vec<i64>,
    end_ms: i64,
) -> Result<WeeklyReport, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_weekly_report(&day_starts, end_ms)
        .map_err(|e| format!("Error fetching weekly report: {e}"))
}

/// Roadmap item 24: the recorded sessions behind the timeline page for one
/// window, each clipped to `[start_time, end_time)` and ordered by clipped
/// start. Callers compute the range from *local* day boundaries and pass
/// epoch milliseconds, like [`get_grouped_data`].
#[tauri::command]
pub async fn get_timeline_sessions(
    db: State<'_, DbState>,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<TimelineSession>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_timeline_sessions(start_time, end_time)
        .map_err(|e| format!("Error fetching timeline sessions: {e}"))
}

/// Roadmap item 27: the tracked sessions of one window for the trends
/// page — the client buckets them by local hour and day of week, picks
/// the longest focus blocks and counts app switches. The window comes
/// from client-computed local boundaries like every other aggregate; the
/// query itself is timezone-free (see `database/trends.rs`).
#[tauri::command]
pub async fn get_trends_sessions(
    db: State<'_, DbState>,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<TrendSession>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_trends_sessions(start_time, end_time)
        .map_err(|e| format!("Error fetching trends sessions: {e}"))
}

/// Roadmap item 28: the whole tracked sessions of **one app** starting in
/// `[start_time, end_time)`, for the per-app detail page. Same contract
/// as [`get_trends_sessions`] narrowed to one app: whole, never clipped,
/// ordered by `(start_time, id)`; the client buckets them by local day.
#[tauri::command]
pub async fn get_app_sessions(
    db: State<'_, DbState>,
    app_name: String,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<TrendSession>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_app_sessions(&app_name, start_time, end_time)
        .map_err(|e| format!("Error fetching app sessions: {e}"))
}

/// Roadmap item 28: the whole tracked sessions of **one category** (by
/// id) starting in `[start_time, end_time)`, for the per-category detail
/// page. Same contract as [`get_app_sessions`]; rows without a category
/// never match an id.
#[tauri::command]
pub async fn get_category_sessions(
    db: State<'_, DbState>,
    category_id: i64,
    start_time: i64,
    end_time: i64,
) -> Result<Vec<TrendSession>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_category_sessions(category_id, start_time, end_time)
        .map_err(|e| format!("Error fetching category sessions: {e}"))
}

/// Roadmap item 29: recorded sessions whose app name or window title
/// contains `term` — case-insensitive, literal and parameterized, most
/// recent first, at most `limit` rows. Same session shape as
/// [`get_trends_sessions`], so the client renders results with the
/// formatters and contract the detail pages already use. An empty or
/// whitespace-only `term` matches nothing without scanning the rows.
#[tauri::command]
pub async fn search_activity(
    db: State<'_, DbState>,
    term: String,
    limit: i64,
) -> Result<Vec<TrendSession>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .search_activity(&term, limit)
        .map_err(|e| format!("Error searching activity: {e}"))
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

/// Converts epoch milliseconds to a UTC timestamp, rejecting values
/// outside chrono's supported range with a friendly error instead of a
/// panic or a silently wrong time.
fn millis_to_utc(ms: i64, name: &str) -> Result<DateTime<Utc>, String> {
    DateTime::from_timestamp_millis(ms)
        .ok_or_else(|| format!("{name} is outside the supported timestamp range"))
}

/// Roadmap item 20: creates a manual entry — time the user typed in
/// rather than time the collector observed. Times are epoch milliseconds
/// (the same convention as the delete commands); the backend never does
/// timezone or calendar derivation. Returns the new row's id. The row is
/// flagged manual, so the collector never treats it as the open session
/// to extend, and it is categorized exactly like a recorded row.
#[tauri::command]
pub async fn create_manual_entry(
    db: State<'_, DbState>,
    start_time_ms: i64,
    end_time_ms: i64,
    title: String,
    app_name: String,
) -> Result<i64, String> {
    let start = millis_to_utc(start_time_ms, "start_time_ms")?;
    let end = millis_to_utc(end_time_ms, "end_time_ms")?;
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .insert_manual_entry(start, end, &title, &app_name)
        .map_err(|e| format!("Error creating manual entry: {e}"))
}

/// Roadmap item 20: edits one entry's times, title and app name. The
/// manual flag, the category and the project/tag links are deliberately
/// NOT touched here — an edit corrects what was recorded or typed, not
/// how the row is classified or linked. Times are epoch milliseconds.
/// Returns the number of updated rows; a missing id fails loudly with
/// "Entry {id} does not exist", never as a silent no-op.
#[tauri::command]
pub async fn update_entry(
    db: State<'_, DbState>,
    id: i64,
    start_time_ms: i64,
    end_time_ms: i64,
    title: String,
    app_name: String,
) -> Result<usize, String> {
    let start = millis_to_utc(start_time_ms, "start_time_ms")?;
    let end = millis_to_utc(end_time_ms, "end_time_ms")?;
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .update_entry(id, start, end, &title, &app_name)
        .map_err(|e| entity_error("Entry", id, "updating", e))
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

/// Roadmap item 30: exports the weekly report for the window the caller is
/// viewing (the same `day_starts`/`end_ms` [`get_weekly_report`] takes) as
/// the long `kind,key,value_ms` CSV. The report is recomputed from the
/// database under the lock and serialized in memory before the file write,
/// so the file can never disagree with the data the page rendered. Returns
/// the number of days the report covers.
#[tauri::command]
pub async fn export_weekly_report_csv(
    db: State<'_, DbState>,
    path: String,
    day_starts: Vec<i64>,
    end_ms: i64,
) -> Result<usize, String> {
    let report = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_weekly_report(&day_starts, end_ms)
        .map_err(|e| format!("Error fetching weekly report: {e}"))?;
    let csv = weekly_report_to_csv(&report);
    let days = report.days.len();

    std::fs::write(&path, csv).map_err(|e| format!("Error writing CSV file: {e}"))?;
    info!("Exported weekly report ({days} days) to {path}");
    Ok(days)
}

/// Same as [`export_weekly_report_csv`] but as the pretty-printed report
/// object itself — the same camelCase shape the page receives over IPC.
#[tauri::command]
pub async fn export_weekly_report_json(
    db: State<'_, DbState>,
    path: String,
    day_starts: Vec<i64>,
    end_ms: i64,
) -> Result<usize, String> {
    let report = db
        .lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_weekly_report(&day_starts, end_ms)
        .map_err(|e| format!("Error fetching weekly report: {e}"))?;
    let json = weekly_report_to_json(&report);
    let days = report.days.len();

    std::fs::write(&path, json).map_err(|e| format!("Error writing JSON file: {e}"))?;
    info!("Exported weekly report ({days} days) to {path}");
    Ok(days)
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

fn category_error(id: i64, action: &str, e: Box<dyn std::error::Error>) -> String {
    entity_error("Category", id, action, e)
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
    entity_error("Rule", id, action, e)
}

// ---------------------------------------------------------------------
// Projects and tags (roadmap item 19)
// ---------------------------------------------------------------------

/// Roadmap item 19: all projects in id order.
#[tauri::command]
pub async fn get_projects(db: State<'_, DbState>) -> Result<Vec<Project>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_projects()
        .map_err(|e| format!("Error loading projects: {e}"))
}

/// Roadmap item 19: creates a project. Fails when the name is already in
/// use (pre-checked in the database layer).
#[tauri::command]
pub async fn create_project(db: State<'_, DbState>, name: String) -> Result<Project, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .create_project(&name)
        .map_err(|e| format!("Error creating project: {e}"))
}

/// Roadmap item 19: renames a project. Its links survive untouched.
#[tauri::command]
pub async fn update_project(db: State<'_, DbState>, id: i64, name: String) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .update_project(id, &name)
        .map_err(|e| entity_error("Project", id, "updating", e))
}

/// Roadmap item 19: deletes a project and the links pointing at it.
/// Entries and categories survive — deleting a project never deletes
/// recorded time.
#[tauri::command]
pub async fn delete_project(db: State<'_, DbState>, id: i64) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .delete_project(id)
        .map_err(|e| entity_error("Project", id, "deleting", e))
}

/// Roadmap item 19: all tags in id order.
#[tauri::command]
pub async fn get_tags(db: State<'_, DbState>) -> Result<Vec<Tag>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_tags()
        .map_err(|e| format!("Error loading tags: {e}"))
}

/// Roadmap item 19: creates a tag. Fails when the name is already in use.
#[tauri::command]
pub async fn create_tag(db: State<'_, DbState>, name: String) -> Result<Tag, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .create_tag(&name)
        .map_err(|e| format!("Error creating tag: {e}"))
}

/// Roadmap item 19: renames a tag. Its links survive untouched.
#[tauri::command]
pub async fn update_tag(db: State<'_, DbState>, id: i64, name: String) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .update_tag(id, &name)
        .map_err(|e| entity_error("Tag", id, "updating", e))
}

/// Roadmap item 19: deletes a tag and every link pointing at it. Entries
/// and categories survive.
#[tauri::command]
pub async fn delete_tag(db: State<'_, DbState>, id: i64) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .delete_tag(id)
        .map_err(|e| entity_error("Tag", id, "deleting", e))
}

/// Roadmap item 19: an entry's projects, in id order.
#[tauri::command]
pub async fn get_entry_projects(
    db: State<'_, DbState>,
    entry_id: i64,
) -> Result<Vec<Project>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_entry_projects(entry_id)
        .map_err(|e| entity_error("Entry", entry_id, "loading", Box::new(e)))
}

/// Roadmap item 19: replaces an entry's projects with exactly
/// `project_ids` (full-set-replace, de-duplicated). Fails when the entry
/// or one of the projects does not exist, leaving the current links
/// untouched.
#[tauri::command]
pub async fn set_entry_projects(
    db: State<'_, DbState>,
    entry_id: i64,
    project_ids: Vec<i64>,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .set_entry_projects(entry_id, &project_ids)
        .map_err(|e| entity_error("Entry", entry_id, "setting projects for", e))
}

/// Roadmap item 19: an entry's tags, in id order.
#[tauri::command]
pub async fn get_entry_tags(db: State<'_, DbState>, entry_id: i64) -> Result<Vec<Tag>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_entry_tags(entry_id)
        .map_err(|e| entity_error("Entry", entry_id, "loading", Box::new(e)))
}

/// Roadmap item 19: replaces an entry's tags with exactly `tag_ids`
/// (full-set-replace, de-duplicated). Same failure behaviour as
/// `set_entry_projects`.
#[tauri::command]
pub async fn set_entry_tags(
    db: State<'_, DbState>,
    entry_id: i64,
    tag_ids: Vec<i64>,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .set_entry_tags(entry_id, &tag_ids)
        .map_err(|e| entity_error("Entry", entry_id, "setting tags for", e))
}

/// Roadmap item 19: a category's projects, in id order.
#[tauri::command]
pub async fn get_category_projects(
    db: State<'_, DbState>,
    category_id: i64,
) -> Result<Vec<Project>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_category_projects(category_id)
        .map_err(|e| entity_error("Category", category_id, "loading", Box::new(e)))
}

/// Roadmap item 19: replaces a category's projects with exactly
/// `project_ids`. Same failure behaviour as `set_entry_projects`.
#[tauri::command]
pub async fn set_category_projects(
    db: State<'_, DbState>,
    category_id: i64,
    project_ids: Vec<i64>,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .set_category_projects(category_id, &project_ids)
        .map_err(|e| entity_error("Category", category_id, "setting projects for", e))
}

/// Roadmap item 19: a category's tags, in id order.
#[tauri::command]
pub async fn get_category_tags(
    db: State<'_, DbState>,
    category_id: i64,
) -> Result<Vec<Tag>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_category_tags(category_id)
        .map_err(|e| entity_error("Category", category_id, "loading", Box::new(e)))
}

/// Roadmap item 19: replaces a category's tags with exactly `tag_ids`.
/// Same failure behaviour as `set_entry_projects`.
#[tauri::command]
pub async fn set_category_tags(
    db: State<'_, DbState>,
    category_id: i64,
    tag_ids: Vec<i64>,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .set_category_tags(category_id, &tag_ids)
        .map_err(|e| entity_error("Category", category_id, "setting tags for", e))
}

/// Roadmap item 19: every entry carrying `tag_id`, oldest first — the
/// "filtering by tag works" acceptance criterion. A tag without links
/// (or a deleted one) matches nothing.
#[tauri::command]
pub async fn get_entries_for_tag(
    db: State<'_, DbState>,
    tag_id: i64,
) -> Result<Vec<ActivityEntry>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .entries_for_tag(tag_id)
        .map_err(|e| format!("Error loading tagged entries: {e}"))
}

/// Roadmap item 19: every entry's stable id, oldest first — the UI's
/// handle for asking which entries carry which tags. `ActivityEntry`
/// itself stays id-free: its shape is frozen by the CSV/JSON export.
#[tauri::command]
pub async fn get_all_entry_ids(db: State<'_, DbState>) -> Result<Vec<i64>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .all_entry_ids()
        .map_err(|e| format!("Error loading entry ids: {e}"))
}

// ---------------------------------------------------------------------
// Goals (roadmap item 32)
// ---------------------------------------------------------------------

/// Roadmap item 32: every goal, in id order — the seed for the goal list
/// the UI will grow in item 36. Progress tracking arrives with item 33.
#[tauri::command]
pub async fn get_goals(db: State<'_, DbState>) -> Result<Vec<Goal>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .list_goals()
        .map_err(|e| format!("Error loading goals: {e}"))
}

/// Roadmap item 32: creates a goal. Fails when `kind`, `scope_type` or
/// `period` is not one of the allowed values, when `target_minutes` is not
/// positive, when the scope is malformed (an app goal needs a non-empty app
/// name; a category goal needs an existing category id), or when an
/// identical goal — same kind, scope and period — already exists.
#[tauri::command]
pub async fn create_goal(
    db: State<'_, DbState>,
    kind: String,
    scope_type: String,
    scope_value: String,
    period: String,
    target_minutes: i64,
) -> Result<Goal, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .create_goal(&kind, &scope_type, &scope_value, &period, target_minutes)
        .map_err(|e| format!("Error creating goal: {e}"))
}

/// Roadmap item 32: updates a goal in place, with the same validation and
/// duplicate check as creation — an update may keep its own shape, only
/// collisions with **other** goals are rejected.
#[tauri::command]
pub async fn update_goal(
    db: State<'_, DbState>,
    id: i64,
    kind: String,
    scope_type: String,
    scope_value: String,
    period: String,
    target_minutes: i64,
) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .update_goal(
            id,
            &kind,
            &scope_type,
            &scope_value,
            &period,
            target_minutes,
        )
        .map_err(|e| goal_error(id, "updating", e))
}

/// Roadmap item 32: deletes a goal. Recorded time is never touched — a
/// goal is a target, not a link.
#[tauri::command]
pub async fn delete_goal(db: State<'_, DbState>, id: i64) -> Result<(), String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .delete_goal(id)
        .map_err(|e| goal_error(id, "deleting", e))
}

/// Maps a goal CRUD error to a readable message — same shape as
/// [`rule_error`]: a missing id must not surface as a bare "Query returned
/// no rows"; validation failures are already friendly errors produced by
/// the database layer.
fn goal_error(id: i64, action: &str, e: Box<dyn std::error::Error>) -> String {
    entity_error("Goal", id, action, e)
}

/// Roadmap item 33: the progress of every goal against its current period
/// (today for `"day"` goals, this week for `"week"` goals). The caller
/// computes the calendar anchors from *local* midnight / Monday boundaries
/// and passes epoch milliseconds, exactly like [`get_dashboard_summary`] —
/// the backend never derives calendar days itself. `day_start_ms` must lie
/// inside `[week_start_ms, week_start_ms + 7 days)`.
#[tauri::command]
pub async fn get_goal_progress(
    db: State<'_, DbState>,
    day_start_ms: i64,
    week_start_ms: i64,
) -> Result<Vec<GoalProgress>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_goal_progress(day_start_ms, week_start_ms)
        .map_err(|e| format!("Error loading goal progress: {e}"))
}

/// Roadmap item 33: one history point per requested day for a single goal —
/// the tracked milliseconds inside that goal's scope, always per-day even
/// for `"week"` goals (the daily contributions of the week). The day starts
/// are the caller's, in the order the caller wants them back (like the
/// weekly report's day starts). A missing goal fails with
/// "Goal {id} does not exist".
#[tauri::command]
pub async fn get_goal_history(
    db: State<'_, DbState>,
    id: i64,
    day_starts: Vec<i64>,
) -> Result<Vec<GoalHistoryPoint>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_goal_history(id, &day_starts)
        .map_err(|e| goal_error(id, "loading", e))
}

/// Roadmap item 33: the current streak of every goal. Besides the progress
/// windows, `now_ms` anchors "the present" — it must lie inside
/// `[day_start_ms, day_start_ms + 24 h)` **and** inside
/// `[week_start_ms, week_start_ms + 7 d)`; the second bound is checked
/// explicitly, because a late-Sunday `day_start_ms` does not imply it (a
/// `now_ms` past the week's end would otherwise measure week goals
/// against a completed week and reset every streak). A streak counts
/// consecutive periods that met the goal; an in-progress period that has
/// not counted yet neither extends nor breaks it (it can still count),
/// while a completed period that missed the target resets the streak to
/// zero.
#[tauri::command]
pub async fn get_goal_streaks(
    db: State<'_, DbState>,
    day_start_ms: i64,
    week_start_ms: i64,
    now_ms: i64,
) -> Result<Vec<GoalStreak>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_goal_streaks(day_start_ms, week_start_ms, now_ms)
        .map_err(|e| format!("Error loading goal streaks: {e}"))
}

/// Roadmap item 36: the newest collector-recorded activity and its
/// category's productivity level. The focus page polls this while a
/// session runs; the distracting-app warning fires only when the level is
/// `"distracting"` (an uncategorised row has no level and never warns).
/// `None` when nothing has been recorded yet.
#[tauri::command]
pub async fn get_current_activity(
    db: State<'_, DbState>,
) -> Result<Option<CurrentActivity>, String> {
    db.lock()
        .map_err(|e| format!("Database lock error: {e}"))?
        .get_current_activity()
        .map_err(|e| format!("Error loading current activity: {e}"))
}

/// Maps a CRUD error for any entity to a readable message: a missing id
/// must never surface as a bare "Query returned no rows" (the database
/// layer signals one with [`duckdb::Error::QueryReturnedNoRows`]); anything
/// else keeps the original text, which for pre-check violations is already
/// friendly ("Project name \"x\" is already in use"). `label` is the
/// capitalized entity name — "Category", "Rule", "Project", "Tag", "Entry"
/// — and the action message uses its lowercased form ("Error updating
/// category: …").
fn entity_error(label: &str, id: i64, action: &str, e: Box<dyn std::error::Error>) -> String {
    let is_no_rows = e
        .downcast_ref::<duckdb::Error>()
        .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows));
    if is_no_rows {
        format!("{label} {id} does not exist")
    } else {
        format!("Error {action} {}: {e}", label.to_lowercase())
    }
}
