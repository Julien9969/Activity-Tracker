use std::path::PathBuf;
use tauri::Manager;

pub fn get_exe_dir(app: Option<&tauri::AppHandle>) -> PathBuf {
    if let Some(app) = app {
        if let Ok(dir) = app.path().executable_dir() {
            return dir;
        }
    }

    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|parent| parent.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Path of the activity database.
///
/// The `ACTIVITY_DB_PATH` environment variable overrides the default location
/// so tests (and power users) can point the app at a database of their choice;
/// the default keeps existing data where it is (`<exe dir>/activity_records.duckdb`).
pub fn database_path(app: Option<&tauri::AppHandle>) -> PathBuf {
    if let Ok(custom) = std::env::var("ACTIVITY_DB_PATH") {
        // Trim so accidental trailing whitespace (common on Windows) cannot
        // create a near-miss filename that looks like the intended one.
        let custom = custom.trim();
        if !custom.is_empty() {
            return PathBuf::from(custom);
        }
    }
    get_exe_dir(app).join("activity_records.duckdb")
}
