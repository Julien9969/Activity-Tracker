pub mod timeline;

use crate::shared::structs::{ActivityEntry, GroupedEntry};
use duckdb::{params, Connection, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::{debug, info, warn};

/// Shared database handle, stored in Tauri managed state as `Mutex<Database>`.
pub type DbState = Mutex<Database>;

/// Columns the UI is allowed to group activity by.
/// `group_by` reaches this crate from the frontend, so it is checked against
/// this allowlist instead of being interpolated into SQL.
const GROUPABLE_COLUMNS: &[&str] = &["app_name", "process_path", "title"];

/// Owns the DuckDB connection. All database access goes through this type so
/// tests can open isolated temporary databases without touching globals.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Opens (creating it if needed) the database at `path` and ensures the
    /// schema exists. Non-destructive: existing data is kept.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::initialize(&conn)?;
        info!("Database initialized at {}", path.display());
        Ok(Self { conn })
    }

    fn initialize(conn: &Connection) -> Result<()> {
        conn.execute(
            "CREATE TABLE IF NOT EXISTS activityRecords (
                start_time TIMESTAMP,
                end_time TIMESTAMP,
                title TEXT,
                process_path TEXT,
                app_name TEXT,
                is_idle BOOLEAN,
                is_audio_playing BOOLEAN
            )",
            params![],
        )?;
        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_start_time ON activityRecords(start_time)",
            params![],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS icons_entries (
                process_path TEXT PRIMARY KEY,
                icon_path TEXT
            )",
            params![],
        )?;
        Ok(())
    }

    pub fn insert_activity_entry(&self, entry: &ActivityEntry) -> Result<()> {
        self.conn.execute(
            "INSERT INTO activityRecords
            (start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing)
            VALUES (?, ?, ?, ?, ?, ?, ?)",
            params![
                entry.start_time,
                entry.end_time,
                entry.title,
                entry.process_path.to_str().unwrap_or_default(),
                entry.app_name,
                entry.is_idle,
                entry.is_audio_playing,
            ],
        )?;
        Ok(())
    }

    pub fn get_latest_entry(&self) -> Result<Option<ActivityEntry>> {
        let latest_entry = self.conn.query_row(
            "SELECT start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing
            FROM activityRecords ORDER BY start_time DESC LIMIT 1",
            [],
            |row| {
                Ok(ActivityEntry {
                    start_time: row.get(0)?,
                    end_time: row.get(1)?,
                    title: row.get(2)?,
                    process_path: PathBuf::from(row.get::<_, String>(3)?),
                    app_name: row.get(4)?,
                    is_idle: row.get(5)?,
                    is_audio_playing: row.get(6)?,
                })
            },
        );

        match latest_entry {
            Ok(entry) => Ok(Some(entry)),
            Err(duckdb::Error::QueryReturnedNoRows) => {
                debug!("Table is empty");
                Ok(None)
            }
            Err(e) => {
                warn!("Error fetching latest entry: {}", e);
                Err(e)
            }
        }
    }

    /// Extends the newest entry's `end_time` (and keeps its idle/audio flags in
    /// sync). Returns the number of updated rows.
    pub fn update_latest_entry(&self, entry: &ActivityEntry) -> Result<usize> {
        let rows = self.conn.execute(
            "UPDATE activityRecords SET
            end_time = ?, is_idle = ?, is_audio_playing = ?
            WHERE start_time = (SELECT MAX(start_time) FROM activityRecords)",
            params![entry.end_time, entry.is_idle, entry.is_audio_playing],
        )?;

        if rows == 0 {
            debug!("No rows updated, no entry found to update");
        } else {
            debug!("Updated latest entry successfully");
        }
        Ok(rows)
    }

    pub fn get_grouped_entry(
        &self,
        group_by: &str,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> std::result::Result<Vec<GroupedEntry>, Box<dyn std::error::Error>> {
        if !GROUPABLE_COLUMNS.contains(&group_by) {
            return Err(format!("Unsupported group_by column: {group_by}").into());
        }

        let sql = format!(
            "SELECT {group_by} as name, SUM(epoch_ms(end_time) - epoch_ms(start_time)) as total_ms \
            FROM activityRecords \
            WHERE epoch_ms(start_time) >= ? AND epoch_ms(start_time) < ? AND (is_idle = 0 OR is_audio_playing = 1) \
            GROUP BY {group_by} \
            ORDER BY total_ms DESC"
        );
        let mut stmt = self.conn.prepare(&sql)?;

        let mut entries = Vec::new();
        let mut rows = stmt.query(params![start_time_ms, end_time_ms])?;

        while let Some(row) = rows.next()? {
            entries.push(GroupedEntry {
                name: row.get(0)?,
                total_ms: row.get(1)?,
            });
        }

        Ok(entries)
    }

    pub fn get_icon_path_for_process(
        &self,
        process_path: &str,
    ) -> std::result::Result<Option<PathBuf>, Box<dyn std::error::Error>> {
        let mut stmt = self
            .conn
            .prepare("SELECT icon_path FROM icons_entries WHERE process_path = ?")?;
        let res = stmt.query_row(params![process_path], |row| row.get::<_, String>(0));

        match res {
            Ok(p) => Ok(Some(PathBuf::from(p))),
            Err(duckdb::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(Box::new(e)),
        }
    }

    pub fn upsert_icon_entry(
        &self,
        process_path: &str,
        icon_path: &Path,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let icon_path_str = icon_path.to_str().unwrap_or_default();

        let rows = self.conn.execute(
            "UPDATE icons_entries SET icon_path = ? WHERE process_path = ?",
            params![icon_path_str, process_path],
        )?;

        if rows == 0 {
            self.conn.execute(
                "INSERT INTO icons_entries(process_path, icon_path) VALUES (?, ?)",
                params![process_path, icon_path_str],
            )?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};
    use tempfile::TempDir;

    fn ts(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn entry(app: &str, start: &str, end: &str, is_idle: bool) -> ActivityEntry {
        ActivityEntry {
            start_time: ts(start),
            end_time: ts(end),
            title: format!("{app} title"),
            process_path: PathBuf::from(format!("C:\\Program Files\\{app}\\{app}.exe")),
            app_name: app.to_string(),
            is_idle,
            is_audio_playing: false,
        }
    }

    /// Each test gets its own temporary database; the real one is never opened.
    fn test_db() -> (TempDir, Database) {
        let dir = TempDir::new().expect("create temp dir");
        let db = Database::open(&dir.path().join("test.duckdb")).expect("open test db");
        (dir, db)
    }

    #[test]
    fn open_is_non_destructive_and_idempotent() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("test.duckdb");

        {
            let db = Database::open(&path).unwrap();
            db.insert_activity_entry(&entry(
                "App",
                "2026-01-01T10:00:00Z",
                "2026-01-01T10:05:00Z",
                false,
            ))
            .unwrap();
        }
        // Re-open the same file: schema creation must not wipe existing rows.
        let db = Database::open(&path).unwrap();
        let latest = db.get_latest_entry().unwrap();
        assert!(latest.is_some(), "data must survive a re-open");
        assert_eq!(latest.unwrap().app_name, "App");
    }

    #[test]
    fn insert_and_get_latest_roundtrip() {
        let (_dir, db) = test_db();
        assert!(db.get_latest_entry().unwrap().is_none());

        let e = entry(
            "Firefox",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:00:05Z",
            false,
        );
        db.insert_activity_entry(&e).unwrap();

        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "Firefox");
        assert_eq!(latest.start_time, e.start_time);
        assert_eq!(latest.end_time, e.end_time);
        assert_eq!(latest.title, e.title);
        assert_eq!(latest.process_path, e.process_path);
        assert!(!latest.is_idle);
        assert!(!latest.is_audio_playing);
    }

    #[test]
    fn get_latest_returns_most_recent_by_start_time() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Old",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "New",
            "2026-01-02T09:00:00Z",
            "2026-01-02T09:05:00Z",
            true,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Middle",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:05:00Z",
            false,
        ))
        .unwrap();

        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "New");
    }

    #[test]
    fn update_latest_extends_end_time() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "App",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:00:05Z",
            false,
        ))
        .unwrap();

        let updated = entry("App", "2026-01-01T10:00:00Z", "2026-01-01T10:30:00Z", false);
        let rows = db.update_latest_entry(&updated).unwrap();
        assert_eq!(rows, 1);

        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.end_time, updated.end_time);
    }

    #[test]
    fn update_latest_on_empty_table_updates_nothing() {
        let (_dir, db) = test_db();
        let rows = db
            .update_latest_entry(&entry(
                "App",
                "2026-01-01T10:00:00Z",
                "2026-01-01T10:00:05Z",
                false,
            ))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn grouped_entry_aggregates_by_app_and_filters_idle() {
        let (_dir, db) = test_db();
        // 10 minutes of VS Code, active.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:10:00Z",
            false,
        ))
        .unwrap();
        // 5 minutes of idle Firefox: excluded from the "active" aggregation.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            true,
        ))
        .unwrap();
        // 3 minutes of audio-playing idle: counted as active.
        let mut audio = entry(
            "Spotify",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:03:00Z",
            true,
        );
        audio.is_audio_playing = true;
        db.insert_activity_entry(&audio).unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let grouped = db.get_grouped_entry("app_name", start, end).unwrap();

        let names: Vec<&str> = grouped.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["Code", "Spotify"],
            "idle without audio must be filtered out"
        );
        let code = grouped.iter().find(|g| g.name == "Code").unwrap();
        assert_eq!(code.total_ms, 10 * 60 * 1000);
        let spotify = grouped.iter().find(|g| g.name == "Spotify").unwrap();
        assert_eq!(spotify.total_ms, 3 * 60 * 1000);
    }

    #[test]
    fn grouped_entry_respects_time_range() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "App",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:10:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "App",
            "2026-06-01T10:00:00Z",
            "2026-06-01T10:10:00Z",
            false,
        ))
        .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-02-01T00:00:00Z").timestamp_millis();
        let grouped = db.get_grouped_entry("app_name", start, end).unwrap();

        assert_eq!(grouped.len(), 1);
        assert_eq!(
            grouped[0].total_ms,
            10 * 60 * 1000,
            "only the January entry is in range"
        );
    }

    #[test]
    fn grouped_entry_rejects_unsupported_columns() {
        let (_dir, db) = test_db();
        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();

        // Injection attempts and arbitrary columns must be refused, not executed.
        for bad in [
            "*",
            "app_name; DROP TABLE activityRecords",
            "1=1",
            "start_time",
        ] {
            let err = db.get_grouped_entry(bad, start, end).unwrap_err();
            assert!(err.to_string().contains("Unsupported group_by column"));
        }
        // The table must still be intact.
        assert!(db.get_latest_entry().is_ok());
    }

    #[test]
    fn icon_cache_roundtrip_and_update() {
        let (_dir, db) = test_db();
        assert!(db
            .get_icon_path_for_process("C:\\app.exe")
            .unwrap()
            .is_none());

        let first = Path::new("C:\\assets\\abc.png");
        db.upsert_icon_entry("C:\\app.exe", first).unwrap();
        assert_eq!(
            db.get_icon_path_for_process("C:\\app.exe").unwrap(),
            Some(first.to_path_buf())
        );

        // Upserting the same process path updates instead of duplicating.
        let second = Path::new("C:\\assets\\def.png");
        db.upsert_icon_entry("C:\\app.exe", second).unwrap();
        assert_eq!(
            db.get_icon_path_for_process("C:\\app.exe").unwrap(),
            Some(second.to_path_buf())
        );
    }
}
