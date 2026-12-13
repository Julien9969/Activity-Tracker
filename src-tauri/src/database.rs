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

/// One step of the schema evolution. `version` is the schema version the
/// database is brought **to**; migrations run in ascending order and only
/// when the database records a version below it.
struct Migration {
    version: u32,
    apply: fn(&Connection) -> Result<()>,
}

/// All migrations, in order. v1 is the baseline schema that older app versions
/// created implicitly with `CREATE TABLE IF NOT EXISTS`; because every step is
/// idempotent, running v1 against a legacy database is a no-op that only adds
/// the `schema_meta` bookkeeping — no existing row is touched.
///
/// If a migration fails midway the version is not advanced (it is written
/// last), so the next open retries — safely, because every statement is
/// `IF NOT EXISTS` or an insert into a table the same migration just created.
const MIGRATIONS: &[Migration] = &[Migration {
    version: 1,
    apply: migrate_v1,
}];

fn migrate_v1(conn: &Connection) -> Result<()> {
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
    // PRIMARY KEY (not just UNIQUE): if the `version > current` guard in
    // `open` ever regressed and a migration re-ran, the bookkeeping INSERT
    // would fail loudly instead of silently accumulating duplicate rows.
    conn.execute(
        "CREATE TABLE IF NOT EXISTS schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
        params![],
    )?;
    // Bookkeeping last: a crash before this line leaves the version behind,
    // so the migration is retried on the next open.
    conn.execute("INSERT INTO schema_meta(version) VALUES (1)", params![])?;
    Ok(())
}

/// Owns the DuckDB connection. All database access goes through this type so
/// tests can open isolated temporary databases without touching globals.
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Opens (creating it if needed) the database at `path` and brings its
    /// schema up to date. Non-destructive: existing data is kept.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        let current = Self::read_schema_version(&conn)?;
        for migration in MIGRATIONS {
            if migration.version > current {
                (migration.apply)(&conn)?;
                info!(
                    "Applied database migration to schema v{}",
                    migration.version
                );
            }
        }
        let db = Self { conn };
        let version = db.schema_version()?;
        if let Some(latest) = MIGRATIONS.last().map(|m| m.version) {
            if version > latest {
                warn!(
                    "Database at {} is schema v{}, newer than this build supports (v{}); \
                     continuing anyway, but unknown features may misbehave",
                    path.display(),
                    version,
                    latest
                );
            }
        }
        info!("Database ready at {} (schema v{})", path.display(), version);
        Ok(db)
    }

    /// Schema version recorded in the database: 0 for a legacy database that
    /// predates `schema_meta`.
    fn read_schema_version(conn: &Connection) -> Result<u32> {
        let has_meta: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM information_schema.tables WHERE table_name = 'schema_meta'",
            [],
            |row| row.get(0),
        )?;
        if !has_meta {
            return Ok(0);
        }
        let version: i64 = conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_meta",
            [],
            |row| row.get(0),
        )?;
        // Clamp: a corrupted/negative version must not wrap to a huge u32 and
        // skip every migration.
        Ok(version.max(0) as u32)
    }

    /// Current schema version of the open database.
    pub fn schema_version(&self) -> Result<u32> {
        Self::read_schema_version(&self.conn)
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
    fn fresh_database_records_schema_version() {
        let (_dir, db) = test_db();
        assert_eq!(db.schema_version().unwrap(), 1);
    }

    #[test]
    fn legacy_database_is_migrated_without_data_loss() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("legacy.duckdb");

        // Build a database the way an old app version would have left it:
        // the baseline tables exist, but there is no schema_meta at all.
        {
            let conn = duckdb::Connection::open(&path).unwrap();
            conn.execute(
                "CREATE TABLE activityRecords (
                    start_time TIMESTAMP,
                    end_time TIMESTAMP,
                    title TEXT,
                    process_path TEXT,
                    app_name TEXT,
                    is_idle BOOLEAN,
                    is_audio_playing BOOLEAN
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE icons_entries (process_path TEXT PRIMARY KEY, icon_path TEXT)",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:05:00',
                    'old title', 'C:\\Program Files\\OldApp\\old.exe', 'OldApp', false, false
                )",
                params![],
            )
            .unwrap();
        }

        // Opening with the current code migrates the file in place.
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 1);

        // Every pre-existing row survived the migration.
        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "OldApp");
        assert_eq!(latest.title, "old title");

        // The migrated schema is fully usable: new writes and reads work.
        db.insert_activity_entry(&entry(
            "NewApp",
            "2026-01-02T09:00:00Z",
            "2026-01-02T09:10:00Z",
            false,
        ))
        .unwrap();
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "NewApp");

        // Re-opening is stable: version stays 1, nothing is duplicated.
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 1);
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM activityRecords", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2, "migration must not duplicate or drop rows");
        // The version guard must also not re-run the migration: exactly one
        // bookkeeping row. (MAX() would hide duplicates, so count explicitly;
        // the PRIMARY KEY on schema_meta.version makes this fail loudly too.)
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", [], |row| row.get(0))
            .unwrap();
        assert_eq!(meta_rows, 1, "re-open must not duplicate schema_meta rows");
    }

    #[test]
    fn migration_retries_after_partial_state() {
        // Simulate a crash partway through v1: schema_meta exists (created by
        // migrate_v1) but the bookkeeping INSERT never landed, so no version
        // is recorded. The next open must retry and finish cleanly.
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("partial.duckdb");
        {
            let conn = duckdb::Connection::open(&path).unwrap();
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            // No rows, no activityRecords, no icons_entries.
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 1);

        // The retried migration created everything that was missing.
        db.insert_activity_entry(&entry(
            "PostCrashApp",
            "2026-01-01T08:00:00Z",
            "2026-01-01T08:05:00Z",
            false,
        ))
        .unwrap();
        assert_eq!(
            db.get_latest_entry().unwrap().unwrap().app_name,
            "PostCrashApp"
        );

        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", [], |row| row.get(0))
            .unwrap();
        assert_eq!(meta_rows, 1);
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

    #[test]
    fn consecutive_same_state_samples_collapse_into_one_session_row() {
        use crate::core::collector::should_extend_session;

        let (_dir, db) = test_db();

        // Simulate the collector loop over synthetic 5-second samples: the
        // first sample inserts a session row, later samples with the same
        // app/state extend it in place.
        let start = ts("2026-01-01T10:00:00Z");
        let mut latest = entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:00:00Z",
            false,
        );
        db.insert_activity_entry(&latest).unwrap();

        for i in 1..=11 {
            let end = start + chrono::TimeDelta::seconds(5 * i);
            let sample = entry("Code", "2026-01-01T10:00:00Z", &end.to_rfc3339(), false);
            assert!(should_extend_session(&latest, "Code", false, false));
            assert_eq!(db.update_latest_entry(&sample).unwrap(), 1);
            latest = sample;
        }

        // Still exactly one row, spanning the 55 seconds covered by the
        // 12 samples (insert at t=0 plus 11 updates at t=5..55).
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM activityRecords", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1, "same-state samples must collapse into one session");
        let row = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(row.start_time, start);
        assert_eq!(row.end_time, start + chrono::TimeDelta::seconds(55));

        // A state change closes the session: the collector inserts a new row
        // and the merged one stays intact.
        assert!(!should_extend_session(&latest, "Firefox", true, false));
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T10:00:55Z",
            "2026-01-01T10:00:55Z",
            true,
        ))
        .unwrap();
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM activityRecords", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2);
    }

    #[test]
    fn year_scale_aggregation_stays_fast() {
        let (_dir, db) = test_db();

        // A year of 5-second samples across 50 apps: 150k rows, inserted in a
        // single bulk statement (row-by-row inserts would measure the wrong
        // thing — this test is about aggregation speed).
        let insert_start = std::time::Instant::now();
        db.conn
            .execute(
                "INSERT INTO activityRecords
                    (start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing)
                SELECT
                    TIMESTAMP '2025-01-01 00:00:00' + INTERVAL '1 second' * (i * 210),
                    TIMESTAMP '2025-01-01 00:00:00' + INTERVAL '1 second' * (i * 210) + INTERVAL '5 seconds',
                    'Sample ' || i,
                    'C:/apps/app' || (i % 50)::VARCHAR || '.exe',
                    'App' || (i % 50)::VARCHAR,
                    (i % 4 = 0),
                    (i % 4 = 2)
                FROM generate_series(1, 150000) AS t(i)",
                params![],
            )
            .expect("bulk insert");
        let insert_elapsed = insert_start.elapsed();

        // Whole-year aggregation grouped by app.
        let agg_start = std::time::Instant::now();
        let entries = db.get_grouped_entry("app_name", 0, i64::MAX).unwrap();
        let agg_elapsed = agg_start.elapsed();

        // Correctness: rows with i % 4 == 0 are idle without audio, so they are
        // excluded (37,500 of 150,000); the other 112,500 rows each span
        // exactly 5,000 ms.
        let total_ms: i64 = entries.iter().map(|e| e.total_ms).sum();
        assert_eq!(total_ms, 112_500 * 5_000);
        assert_eq!(entries.len(), 50, "every app must appear in the result");
        for window in entries.windows(2) {
            assert!(
                window[0].total_ms >= window[1].total_ms,
                "result must be sorted by total_ms DESC"
            );
        }

        // Time budget: a full-year scan of 150k rows should be far below a
        // second on any dev machine; 5s is a generous ceiling that still
        // catches accidental O(n²) regressions.
        assert!(
            agg_elapsed < std::time::Duration::from_secs(5),
            "year-scale aggregation took {agg_elapsed:?}"
        );
        assert!(
            insert_elapsed < std::time::Duration::from_secs(60),
            "bulk insert of 150k rows took {insert_elapsed:?}"
        );
    }
}
