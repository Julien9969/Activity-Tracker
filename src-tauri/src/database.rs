pub mod calendar;
pub mod details;
pub mod report;
pub mod search;
pub mod timeline;
pub mod trends;

use crate::core::categorize;
use crate::shared::structs::{
    ActivityEntry, CategorizationRule, Category, CurrentActivity, DashboardSummary, Goal,
    GoalHistoryPoint, GoalProgress, GoalStreak, GroupedEntry, Project, Settings, Tag, GOAL_KINDS,
    GOAL_PERIODS, GOAL_SCOPE_TYPES, PRODUCTIVITY_LEVELS,
};
use chrono::{DateTime, Utc};
use duckdb::{params, Connection, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::{debug, error, info, warn};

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
/// last), so the next open retries — safely, because every DDL statement is
/// idempotent (`CREATE TABLE/INDEX IF NOT EXISTS`) and the only non-idempotent
/// statements are the bookkeeping INSERTs: the `version > current` guard means
/// they run only while the version row is missing, so a retry inserts it once
/// — and `schema_meta.version` is a PRIMARY KEY, so a regressed guard would
/// fail loudly instead of accumulating duplicate rows.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        apply: migrate_v1,
    },
    Migration {
        version: 2,
        apply: migrate_v2,
    },
    Migration {
        version: 3,
        apply: migrate_v3,
    },
    Migration {
        version: 4,
        apply: migrate_v4,
    },
    Migration {
        version: 5,
        apply: migrate_v5,
    },
    Migration {
        version: 6,
        apply: migrate_v6,
    },
    Migration {
        version: 7,
        apply: migrate_v7,
    },
    Migration {
        version: 8,
        apply: migrate_v8,
    },
    Migration {
        version: 9,
        apply: migrate_v9,
    },
    Migration {
        version: 10,
        apply: migrate_v10,
    },
    Migration {
        version: 11,
        apply: migrate_v11,
    },
];

/// Sensible default categories seeded once on a fresh (or upgraded)
/// database — roadmap item 16. Colours are `#rrggbb` strings the UI can
/// use directly. Seeding is idempotent per id so a crash between the
/// INSERTs and the bookkeeping row retries safely, and defaults the user
/// later deletes are never resurrected (the migration runs only while the
/// recorded version is below 3).
const DEFAULT_CATEGORIES: &[(i64, &str, &str)] = &[
    (1, "Work", "#3b82f6"),
    (2, "Meetings", "#8b5cf6"),
    (3, "Communication", "#06b6d4"),
    (4, "Learning", "#f59e0b"),
    (5, "Personal", "#10b981"),
    (6, "Other", "#6b7280"),
];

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

/// v2 adds the persisted application settings table (roadmap item 6). The
/// settings live as a single JSON document under [`SETTINGS_KEY`], so new
/// settings fields can be added later without another migration
/// (`Settings` uses `#[serde(default)]`). Like v1, every statement is
/// idempotent and the bookkeeping INSERT runs last.
fn migrate_v2(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS app_settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (2)", params![])?;
    Ok(())
}

/// v3 adds the categories table and seeds [`DEFAULT_CATEGORIES`] (roadmap
/// item 16). DuckDB has no auto-increment, so ids are fixed here; user
/// categories pick the next free id in `create_category` under the single
/// database mutex. Every step is idempotent and the bookkeeping INSERT
/// runs last: a crash between the seed INSERTs and the version row retries
/// safely because each default is only inserted when its id is missing.
fn migrate_v3(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS categories (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE,
            color TEXT NOT NULL
        )",
        params![],
    )?;
    for (id, name, color) in DEFAULT_CATEGORIES {
        let exists: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM categories WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        if !exists {
            conn.execute(
                "INSERT INTO categories (id, name, color) VALUES (?1, ?2, ?3)",
                params![id, name, color],
            )?;
        }
    }
    conn.execute("INSERT INTO schema_meta(version) VALUES (3)", params![])?;
    Ok(())
}

/// v4 adds automatic categorization rules and the link from activity rows
/// to categories (roadmap item 17). The column is added conditionally so
/// the migration is idempotent on databases that already have it.
///
/// Deliberately **no foreign keys**: a failed constraint-violating statement
/// poisons a DuckDB connection — every later statement hangs forever or
/// fails with `resource deadlock would occur` (proven during roadmap item
/// 16 and fixed there with pre-checks). Referential integrity is therefore
/// enforced in code instead: `create/update_categorization_rule` check that
/// the target category exists, and `delete_category` clears the referencing
/// rows.
fn migrate_v4(conn: &Connection) -> Result<()> {
    let column_exists: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM information_schema.columns
         WHERE table_name = 'activityRecords' AND column_name = 'category_id'",
        params![],
        |row| row.get(0),
    )?;
    if !column_exists {
        conn.execute(
            "ALTER TABLE activityRecords ADD COLUMN category_id INTEGER",
            params![],
        )?;
    }
    conn.execute(
        "CREATE TABLE IF NOT EXISTS categorization_rules (
            id INTEGER PRIMARY KEY,
            priority INTEGER NOT NULL,
            app_pattern TEXT NOT NULL,
            process_pattern TEXT NOT NULL,
            title_pattern TEXT NOT NULL,
            category_id INTEGER NOT NULL
        )",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (4)", params![])?;
    Ok(())
}

/// v5 adds the productivity level to categories (roadmap item 18): one of
/// `productive` / `neutral` / `distracting` ([`PRODUCTIVITY_LEVELS`]),
/// stored as plain TEXT. `ALTER TABLE ADD COLUMN` cannot carry a portable
/// `NOT NULL DEFAULT` on this DuckDB build, so the column is nullable and
/// every existing row is backfilled to `'neutral'` — the honest default
/// for a category whose productivity nobody has judged yet. The UPDATE is
/// idempotent, so a retry after a crash is safe (bookkeeping row last).
fn migrate_v5(conn: &Connection) -> Result<()> {
    let column_exists: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM information_schema.columns
         WHERE table_name = 'categories' AND column_name = 'productivity_level'",
        params![],
        |row| row.get(0),
    )?;
    if !column_exists {
        conn.execute(
            "ALTER TABLE categories ADD COLUMN productivity_level TEXT",
            params![],
        )?;
    }
    conn.execute(
        "UPDATE categories SET productivity_level = 'neutral'
         WHERE productivity_level IS NULL",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (5)", params![])?;
    Ok(())
}

/// v6 adds projects and tags (roadmap item 19): two plain user-created
/// entities and four many-to-many link tables, plus a stable `id` column on
/// `activityRecords` so entries can be referenced from link tables.
///
/// The `id` backfill assigns every pre-existing row its physical `rowid`
/// (unique per row by construction); every later insert takes `MAX(id)+1`,
/// so ids never collide and are never reused — a deleted entry's id stays
/// dead, and link rows are cleaned up on every deletion path.
///
/// Like the rest of the schema there are **no foreign keys and no composite
/// primary keys**: a constraint-violating statement poisons the connection
/// (item 16's lesson), so link integrity — existing owner, existing
/// targets, no duplicate pairs — is enforced with COUNT pre-checks in
/// code ([`Database::set_links`]).
///
/// Idempotent and crash-retry safe: the column check guards the ALTER, the
/// backfill only fills `NULL` ids (a retry after a crash between the two
/// statements finishes the job), and the bookkeeping row lands last.
fn migrate_v6(conn: &Connection) -> Result<()> {
    let column_exists: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM information_schema.columns
         WHERE table_name = 'activityRecords' AND column_name = 'id'",
        params![],
        |row| row.get(0),
    )?;
    if !column_exists {
        conn.execute(
            "ALTER TABLE activityRecords ADD COLUMN id INTEGER",
            params![],
        )?;
    }
    conn.execute(
        "UPDATE activityRecords SET id = rowid WHERE id IS NULL",
        params![],
    )?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS projects (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE
        )",
        params![],
    )?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS tags (
            id INTEGER PRIMARY KEY,
            name TEXT NOT NULL UNIQUE
        )",
        params![],
    )?;
    // The four many-to-many link tables. Deliberately no PRIMARY KEY and no
    // foreign keys — see the doc comment above; `Database::set_links`
    // de-duplicates the input and pre-checks every target, so no dangling
    // or duplicate pair can reach a table through the API.
    for create in [
        "CREATE TABLE IF NOT EXISTS entry_projects (
            entry_id INTEGER NOT NULL, project_id INTEGER NOT NULL
        )",
        "CREATE TABLE IF NOT EXISTS entry_tags (
            entry_id INTEGER NOT NULL, tag_id INTEGER NOT NULL
        )",
        "CREATE TABLE IF NOT EXISTS category_projects (
            category_id INTEGER NOT NULL, project_id INTEGER NOT NULL
        )",
        "CREATE TABLE IF NOT EXISTS category_tags (
            category_id INTEGER NOT NULL, tag_id INTEGER NOT NULL
        )",
    ] {
        conn.execute(create, params![])?;
    }
    conn.execute("INSERT INTO schema_meta(version) VALUES (6)", params![])?;
    Ok(())
}

/// v7 adds the `manual` flag (roadmap item 20): activity rows created by
/// hand are marked so the collector never treats them as the open session
/// to extend. `DEFAULT FALSE` fills every existing row (all of them are
/// collector-recorded); the `IS NULL` backfill is a safety net for rows
/// that somehow ended up without the flag. Idempotent and crash-retry
/// safe like v6: the column check guards the ALTER, the backfill only
/// fills NULLs, and the bookkeeping row lands last.
fn migrate_v7(conn: &Connection) -> Result<()> {
    let column_exists: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM information_schema.columns
         WHERE table_name = 'activityRecords' AND column_name = 'manual'",
        params![],
        |row| row.get(0),
    )?;
    if !column_exists {
        conn.execute(
            "ALTER TABLE activityRecords ADD COLUMN manual BOOLEAN DEFAULT FALSE",
            params![],
        )?;
    }
    conn.execute(
        "UPDATE activityRecords SET manual = FALSE WHERE manual IS NULL",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (7)", params![])?;
    Ok(())
}

/// v8 adds the `goals` table (roadmap item 32): daily or weekly minimum/
/// maximum time targets scoped to one app or one category. Like every table
/// here it has **no foreign keys and no CHECK constraints** — a
/// constraint-violating statement poisons a DuckDB connection (item 16's
/// lesson, documented on [`migrate_v4`]) — so `kind`/`period`/`scope_type`
/// are validated against the [`GOAL_KINDS`]/[`GOAL_PERIODS`]/
/// [`GOAL_SCOPE_TYPES`] constants and the scoped category's existence is
/// COUNT-pre-checked in code ([`Database::validate_goal`]).
///
/// `scope_value` is TEXT for both scope kinds: an app goal stores the app
/// name, a category goal the category id in decimal text — ids survive
/// renames, and one column keeps the duplicate pre-check a simple equality
/// test. The composite UNIQUE is the safety net the API cannot reach (the
/// pre-check runs first), exactly like `categories.name`. Idempotent and
/// crash-retry safe: the table creation is `IF NOT EXISTS` and the
/// bookkeeping row lands last.
fn migrate_v8(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS goals (
            id INTEGER PRIMARY KEY,
            kind TEXT NOT NULL,
            scope_type TEXT NOT NULL,
            scope_value TEXT NOT NULL,
            period TEXT NOT NULL,
            target_minutes INTEGER NOT NULL,
            UNIQUE (kind, scope_type, scope_value, period)
        )",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (8)", params![])?;
    Ok(())
}

/// v9 adds `goals.created_at` (roadmap item 33): the moment the goal was
/// created. Streak walk-back stops at this timestamp — without it, every
/// period before creation would count toward a streak: for a `"max"` goal a
/// quiet pre-creation day is indistinguishable from a kept limit, so the
/// streak would inflate without bound. Existing goals are backfilled with
/// the migration's own timestamp — the only honest value for a creation
/// moment nobody recorded. Bookkeeping row lands last, so a crash between
/// the steps retries safely (the `WHERE created_at IS NULL` guard makes the
/// backfill idempotent too).
///
/// The backfill is a two-step shape on purpose — the same one migration v5
/// (item 18) settled on, because `ADD COLUMN` on this DuckDB build cannot
/// carry a trustworthy default: a `NOT NULL` constraint is rejected outright
/// ("Adding columns with constraints not yet supported"), and a parenthesized
/// `DEFAULT (CURRENT_TIMESTAMP AT TIME ZONE 'UTC')` — which works fine in
/// `CREATE TABLE` — instead crashes the process with an uncatchable C++
/// exception (verified empirically; this is what v9 originally tried). A
/// bare `DEFAULT CURRENT_TIMESTAMP` is accepted by `ALTER`, but a
/// TIMESTAMPTZ default cast into a TIMESTAMP column is shape-dependent
/// enough to distrust (the `CREATE TABLE` probe measured the machine's
/// **local** wall time, +1 h on a Paris winter machine), which would
/// silently break the crate-wide "naive TIMESTAMP means UTC" convention.
/// So: add the column nullable, then bind `Utc::now()` from Rust — the same
/// instant `create_goal` binds — which is explicit, deterministic and
/// idempotent via the `WHERE created_at IS NULL` guard.
fn migrate_v9(conn: &Connection) -> Result<()> {
    conn.execute(
        "ALTER TABLE goals ADD COLUMN IF NOT EXISTS created_at TIMESTAMP",
        params![],
    )?;
    conn.execute(
        "UPDATE goals SET created_at = ?1 WHERE created_at IS NULL",
        params![Utc::now()],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (9)", params![])?;
    Ok(())
}

/// v10 adds the goal notification dedup table (roadmap item 34): one row
/// per `(goal, period)` pair whose notification the collector has already
/// claimed. No UNIQUE constraint on purpose — the claim is a
/// check-then-insert under the single database mutex with the collector as
/// the only writer, a duplicate row would be harmless (the lookup still
/// finds it), while a constraint violation would poison the DuckDB
/// connection, the failure mode the house rules avoid. `BIGINT` because
/// the epoch-ms anchors exceed `INTEGER`. No index: the table holds at
/// most one row per goal per period and is cleaned through
/// [`Database::delete_goal`] and [`Database::delete_category`], so it
/// stays tiny. Like every migration the statements are idempotent and the
/// bookkeeping INSERT runs last.
fn migrate_v10(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS goal_notifications (
            goal_id INTEGER NOT NULL,
            period_start_ms BIGINT NOT NULL,
            notified_at TIMESTAMP NOT NULL
        )",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (10)", params![])?;
    Ok(())
}

/// v11 adds the daily summary dedup table (roadmap item 37): one row per
/// day whose summary the collector has already claimed. Same shape and
/// same reasoning as [`migrate_v10`]'s `goal_notifications`: no UNIQUE
/// constraint — the claim is a check-then-insert under the single database
/// mutex with the collector as the only writer, so a duplicate row would
/// be harmless (the lookup still finds it) while a constraint violation
/// would poison the DuckDB connection, the failure mode the house rules
/// avoid. `BIGINT` because the epoch-ms day anchor exceeds `INTEGER`. No
/// index: at most one row per day, and unlike the goal claims this table
/// is not cleaned by any delete path — 365 rows a year is negligible
/// (DECISIONS.md, item 37). Idempotent DDL, bookkeeping INSERT last.
fn migrate_v11(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS daily_summaries (
            day_start_ms BIGINT NOT NULL,
            notified_at TIMESTAMP NOT NULL
        )",
        params![],
    )?;
    conn.execute("INSERT INTO schema_meta(version) VALUES (11)", params![])?;
    Ok(())
}

/// Productivity levels are one of three fixed strings ([`PRODUCTIVITY_LEVELS`]);
/// anything else is rejected with a friendly error **before any write** —
/// the same discipline as the category name pre-checks (a DB-level failure
/// here would risk poisoning the connection). Case-sensitive on purpose:
/// the stored values are exactly the three constants.
fn validate_productivity_level(level: &str) -> std::result::Result<(), String> {
    if PRODUCTIVITY_LEVELS.contains(&level) {
        Ok(())
    } else {
        Err(format!(
            "Invalid productivity level \"{level}\": expected productive, neutral or distracting"
        ))
    }
}

/// Escapes LIKE metacharacters for `ESCAPE '!'` matching: the escape
/// character itself first, then `%` and `_`, so a user pattern is matched
/// literally instead of acting as a wildcard.
fn escape_like_pattern(pattern: &str) -> String {
    pattern
        .replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_")
}

/// Key under which the single settings JSON document is stored.
const SETTINGS_KEY: &str = "app";

/// Normalizes a path for same-file comparisons (roadmap item 15 review
/// fix): `canonicalize` resolves symlinks and `.`/`..` components. A
/// backup destination does not exist yet when it is checked, so
/// canonicalizing it fails — canonicalize its parent directory instead
/// and re-append the file name. If even that fails, the raw path is
/// used, which keeps the comparison conservative (only identical
/// spellings then match).
fn resolve_for_comparison(path: &Path) -> PathBuf {
    if let Ok(resolved) = std::fs::canonicalize(path) {
        return resolved;
    }
    let parent = path.parent().unwrap_or(Path::new("."));
    if let (Ok(resolved_parent), Some(file)) = (std::fs::canonicalize(parent), path.file_name()) {
        return resolved_parent.join(file);
    }
    path.to_path_buf()
}

/// Owns the DuckDB connection. All database access goes through this type so
/// tests can open isolated temporary databases without touching globals.
pub struct Database {
    conn: Connection,
    /// The file this database was opened from — the source of truth for
    /// backup/restore (roadmap item 15), which operate on the file itself.
    path: PathBuf,
}

impl Database {
    /// Opens (creating it if needed) the database at `path` and brings its
    /// schema up to date. Non-destructive: existing data is kept.
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::apply_migrations(&conn)?;
        let db = Self {
            conn,
            path: path.to_path_buf(),
        };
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

    /// Runs every migration whose version is above the database's recorded
    /// one. Every statement is idempotent and the bookkeeping INSERT runs
    /// last, so calling this twice on the same connection is safe — which
    /// is what lets `restore_from` migrate a restored file again.
    fn apply_migrations(conn: &Connection) -> Result<()> {
        let current = Self::read_schema_version(conn)?;
        for migration in MIGRATIONS {
            if migration.version > current {
                (migration.apply)(conn)?;
                info!(
                    "Applied database migration to schema v{}",
                    migration.version
                );
            }
        }
        Ok(())
    }

    /// Roadmap item 15: copies the live database file to `dest`.
    ///
    /// Refuses `dest == live path` first: copying the live database onto
    /// itself would truncate the only copy that exists, and
    /// `std::fs::copy` has no same-file guard. The comparison canonicalizes
    /// both paths so differently spelled paths to the same file are caught.
    ///
    /// The copy is written to `<dest>.tmp` and then atomically renamed onto
    /// `dest` (a rename replaces an existing target atomically on NTFS).
    /// A failure — disk full, process kill mid-copy — therefore cannot
    /// destroy a previous good backup at `dest`: the worst case is a
    /// half-written temporary file, which is cleaned up best-effort.
    ///
    /// A `CHECKPOINT` runs first so the write-ahead log is flushed into the
    /// main file — a plain copy of an un-checkpointed database could miss
    /// the newest rows. (Dropping the parked connection below also performs
    /// a clean-shutdown checkpoint; the explicit `CHECKPOINT` is kept so a
    /// WAL flush failure fails early and loudly.) The copy is a complete,
    /// standalone database that opens like any other (verified by tests on
    /// temp paths).
    ///
    /// On Windows DuckDB holds the database file in a way that blocks
    /// external reads (verified empirically), so the connection is parked
    /// on an in-memory database for the duration of the copy and the live
    /// file is reopened afterwards — whatever the copy's outcome. If the
    /// reopen itself fails, the error is logged and the backup's error
    /// (when there is one) takes precedence; until the app restarts,
    /// writes would then go to the in-memory database and be lost — a
    /// residual window documented in DECISIONS.md that no error handling
    /// inside this method can fully close.
    ///
    /// The error type is boxed because this method mixes DuckDB errors
    /// (`CHECKPOINT`, reopen) with file-system errors (`copy`, `rename`),
    /// and `duckdb::Error` has no IO variant.
    pub fn backup_to(
        &mut self,
        dest: &Path,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        if resolve_for_comparison(dest) == resolve_for_comparison(&self.path) {
            return Err(format!(
                "Backup destination is the live database: {}",
                dest.display()
            )
            .into());
        }
        self.conn.execute_batch("CHECKPOINT")?;
        // Park: releases the OS handle on the live file.
        self.conn = Connection::open_in_memory()?;
        // Same directory as `dest` so the rename stays within one volume.
        let tmp = dest.with_file_name(format!(
            "{}.tmp",
            dest.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "activity-backup".to_string())
        ));
        let outcome: std::result::Result<(), Box<dyn std::error::Error>> = (|| {
            std::fs::copy(&self.path, &tmp)?;
            std::fs::rename(&tmp, dest)?;
            Ok(())
        })();
        if outcome.is_err() {
            // Best effort: never leave a half-written temporary copy behind.
            let _ = std::fs::remove_file(&tmp);
        }
        // Reopen the live file whatever happened to the backup.
        match Connection::open(&self.path) {
            Ok(conn) => {
                self.conn = conn;
                match outcome {
                    Ok(()) => {
                        info!("Backed up database to {}", dest.display());
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            }
            Err(reopen_err) => {
                // The live file itself is untouched by a backup, but the
                // connection is parked: without a reopen, every write would
                // go to the in-memory database until the app restarts.
                error!(
                    "Could not reopen the live database after a backup attempt ({reopen_err}); \
                     writes will be lost on restart until the app is restarted"
                );
                match outcome {
                    Err(e) => Err(e),
                    Ok(()) => Err(reopen_err.into()),
                }
            }
        }
    }

    /// Roadmap item 15: replaces the live database file with the contents of
    /// `src` (a backup made by [`Self::backup_to`]) and reopens it, so the
    /// live database afterwards holds exactly the backup's rows.
    ///
    /// Order matters on Windows, where an open file cannot be overwritten
    /// (and DuckDB's open handle blocks both reading and replacing it):
    /// 0. the backup must exist as a file — without this check, DuckDB
    ///    would silently *create* an empty database at a missing path and
    ///    the restore would wipe the live DB with it;
    /// 1. the backup is opened as a probe and checked for the
    ///    `activityRecords` table: a valid DuckDB file that is *not* a
    ///    backup of this app (another tool's database, a freshly created
    ///    file) is rejected here, before the live database is touched. The
    ///    probe is deliberately **not** migrated — migrating it would write
    ///    to a file the user considers a pristine backup;
    /// 2. the live connection is parked on an in-memory database, which
    ///    releases the OS handle on the live file;
    /// 3. the backup is copied to `<live>.tmp` and atomically renamed onto
    ///    the live path — a kill or I/O failure mid-copy cannot leave a
    ///    truncated live database behind (the worst case is a half-written
    ///    `.tmp`, cleaned up best-effort); the live file is then reopened
    ///    and migrated (idempotent, so a no-op for an up-to-date backup).
    ///
    /// If step 3 fails partway, a best-effort reopen of the live file
    /// still runs, so the app is never left parked on an in-memory database
    /// (writes there would be lost on restart); the original error is
    /// reported either way. A backup from a newer build (schema above the
    /// one this build supports) is restored with the same warning
    /// `Database::open` emits.
    ///
    /// The error type is boxed because this method mixes DuckDB errors with
    /// file-system errors, and `duckdb::Error` has no IO variant.
    pub fn restore_from(
        &mut self,
        src: &Path,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        // DuckDB creates a missing file on open; refusing that here is what
        // keeps a bad path from wiping the live database.
        if !src.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("Backup file not found: {}", src.display()),
            )
            .into());
        }
        {
            // Probe: must be a readable DuckDB database that actually holds
            // this app's table. Anything else — corrupt file, foreign
            // database, empty new file — fails before the live one is
            // touched, and the probe file is left untouched (no migration).
            let probe = Connection::open(src)?;
            let has_records: bool = probe.query_row(
                "SELECT COUNT(*) > 0 FROM information_schema.tables \
                 WHERE table_name = 'activityRecords'",
                [],
                |row| row.get(0),
            )?;
            if !has_records {
                return Err(format!(
                    "{} is not a database backup (no activityRecords table)",
                    src.display()
                )
                .into());
            }
        }
        // Park: releases the OS handle on the live file.
        self.conn = Connection::open_in_memory()?;
        let tmp = self.path.with_file_name(format!(
            "{}.tmp",
            self.path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "database".to_string())
        ));
        // One closure so `?` can box both IO and DuckDB errors (an
        // `and_then` chain would lock the error type to the first one).
        let result: std::result::Result<Connection, Box<dyn std::error::Error>> = (|| {
            std::fs::copy(src, &tmp)?;
            std::fs::rename(&tmp, &self.path)?;
            let conn = Connection::open(&self.path)?;
            Self::apply_migrations(&conn)?;
            Ok(conn)
        })();
        match result {
            Ok(conn) => {
                // Mirror `Database::open`'s guard: a restored file from a
                // newer build must not run silently on an unsupported
                // schema. Read best-effort — a failure here must not undo
                // an otherwise successful restore.
                if let Some(latest) = MIGRATIONS.last().map(|m| m.version) {
                    if let Ok(version) = Self::read_schema_version(&conn) {
                        if version > latest {
                            warn!(
                                "Restored database is schema v{}, newer than this build supports (v{}); \
                                 unknown features may misbehave",
                                version, latest
                            );
                        }
                    }
                }
                self.conn = conn;
                info!("Restored database from {}", src.display());
                Ok(())
            }
            Err(e) => {
                // Best effort: never leave a half-written temporary file
                // behind, and reopen the live file so later writes are not
                // silently lost to a parked in-memory database. If this
                // also fails, the original error is what the caller sees.
                let _ = std::fs::remove_file(&tmp);
                if let Ok(conn) = Connection::open(&self.path) {
                    self.conn = conn;
                }
                Err(e)
            }
        }
    }

    /// Inserts many rows in one go (JSON import, roadmap item 15). Returns
    /// the number of inserted rows. A failure partway through leaves the
    /// rows inserted so far in the database — import is not transactional,
    /// which is documented in DECISIONS.md.
    pub fn insert_entries(&self, entries: &[ActivityEntry]) -> Result<usize> {
        let mut count = 0;
        for entry in entries {
            self.insert_activity_entry(entry)?;
            count += 1;
        }
        info!("Inserted {count} activity rows");
        Ok(count)
    }

    /// All categories ordered by id (roadmap item 16), including the
    /// productivity level (item 18). A `NULL` level — only possible on a
    /// hand-written row the migration never saw — reads back as
    /// `"neutral"`.
    pub fn list_categories(&self) -> Result<Vec<Category>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, color, productivity_level FROM categories ORDER BY id")?;
        let mut categories = Vec::new();
        for row in stmt.query_map([], |row| {
            Ok(Category {
                id: row.get(0)?,
                name: row.get(1)?,
                color: row.get(2)?,
                productivity_level: row
                    .get::<_, Option<String>>(3)?
                    .unwrap_or_else(|| "neutral".to_string()),
            })
        })? {
            categories.push(row?);
        }
        Ok(categories)
    }

    /// Creates a category with the given colour and productivity level and
    /// returns it. The id is the next free one — DuckDB has no
    /// auto-increment, and the single database mutex makes the read-then-
    /// insert race-free.
    ///
    /// A duplicate name or an invalid productivity level is rejected by an
    /// explicit **pre-check**, never by a DB-level failure: on this DuckDB
    /// build a statement that fails on a constraint poisons the connection
    /// — every later statement on the same connection then hangs or fails
    /// with "resource deadlock would occur" (observed empirically while
    /// writing these items' tests). The UNIQUE constraint stays in the
    /// schema as a safety net the API cannot reach.
    pub fn create_category(
        &self,
        name: &str,
        color: &str,
        productivity_level: &str,
    ) -> std::result::Result<Category, Box<dyn std::error::Error>> {
        validate_productivity_level(productivity_level)
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
        // "Uncategorized" is the virtual bucket for category-less rows
        // (COALESCE fallback). A real category with the same name would
        // merge with it in every grouped query, so the name is reserved.
        if name == "Uncategorized" {
            return Err("\"Uncategorized\" is a reserved category name".into());
        }
        let taken: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM categories WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        if taken {
            return Err(format!("Category name \"{name}\" is already in use").into());
        }
        let next_id: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) + 1 FROM categories",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO categories (id, name, color, productivity_level)
             VALUES (?1, ?2, ?3, ?4)",
            params![next_id, name, color, productivity_level],
        )?;
        info!("Created category {next_id} ({name}, {productivity_level})");
        Ok(Category {
            id: next_id,
            name: name.to_string(),
            color: color.to_string(),
            productivity_level: productivity_level.to_string(),
        })
    }

    /// Renames, recolours and re-levels a category. Fails when `id` does
    /// not exist ([`duckdb::Error::QueryReturnedNoRows`], which the commands
    /// map to "Category {id} does not exist"), when **another** category
    /// already uses `name`, or when the productivity level is not one of
    /// [`PRODUCTIVITY_LEVELS`] — the latter two rejected by pre-check, for
    /// the same connection-poisoning reason documented on
    /// `create_category`. Renaming a category to its own current name is
    /// not a conflict.
    pub fn update_category(
        &self,
        id: i64,
        name: &str,
        color: &str,
        productivity_level: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        validate_productivity_level(productivity_level)
            .map_err(|e| -> Box<dyn std::error::Error> { e.into() })?;
        self.require_category(id)?;
        // Same reservation as create_category: renaming onto the virtual
        // bucket's name would merge the category with it everywhere.
        if name == "Uncategorized" {
            return Err("\"Uncategorized\" is a reserved category name".into());
        }
        let taken: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM categories WHERE name = ?1 AND id != ?2",
            params![name, id],
            |row| row.get(0),
        )?;
        if taken {
            return Err(format!("Category name \"{name}\" is already in use").into());
        }
        self.conn.execute(
            "UPDATE categories SET name = ?2, color = ?3, productivity_level = ?4
             WHERE id = ?1",
            params![id, name, color, productivity_level],
        )?;
        info!("Updated category {id} ({name}, {productivity_level})");
        Ok(())
    }

    /// Deletes a category, clears the reference from every activity row
    /// that pointed at it (`category_id = NULL`; the rows themselves
    /// survive — deleting a category must never delete recorded time)
    /// **and deletes every categorization rule that routed to it**: a rule
    /// whose category is gone has nothing left to route to, and keeping it
    /// would let the next backfill or insert silently re-assign the
    /// dangling id (which a later `MAX(id)+1` create could even reuse for a
    /// different category). The project and tag links (roadmap item 19)
    /// die with it for the same reason, as do the goals scoped to it
    /// (roadmap item 32): a dangling goal would silently start counting
    /// time for whichever category later reuses the id — along with their
    /// notification claims (roadmap item 34): a stale claim would suppress
    /// the next goal wearing a reused id's first toast. Fails with
    /// [`duckdb::Error::QueryReturnedNoRows`] when `id` does not exist.
    pub fn delete_category(&self, id: i64) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_category(id)?;
        self.conn.execute(
            "DELETE FROM categorization_rules WHERE category_id = ?1",
            params![id],
        )?;
        self.conn.execute(
            "DELETE FROM category_projects WHERE category_id = ?1",
            params![id],
        )?;
        self.conn.execute(
            "DELETE FROM category_tags WHERE category_id = ?1",
            params![id],
        )?;
        // Notification claims die with the goals (roadmap item 34): ids
        // are reused via `MAX(id) + 1`, and an orphaned claim would
        // suppress the next goal's first toast. The subquery must run
        // while the goals still exist.
        self.conn.execute(
            "DELETE FROM goal_notifications
             WHERE goal_id IN (
                 SELECT id FROM goals
                 WHERE scope_type = 'category' AND scope_value = ?1
             )",
            params![id.to_string()],
        )?;
        self.conn.execute(
            "DELETE FROM goals WHERE scope_type = 'category' AND scope_value = ?1",
            params![id.to_string()],
        )?;
        self.conn
            .execute("DELETE FROM categories WHERE id = ?1", params![id])?;
        self.conn.execute(
            "UPDATE activityRecords SET category_id = NULL WHERE category_id = ?1",
            params![id],
        )?;
        info!("Deleted category {id}");
        Ok(())
    }

    /// Fails unless a category with `id` exists — `query_row` on no rows is
    /// exactly [`duckdb::Error::QueryReturnedNoRows`], which the commands
    /// map to a readable "does not exist" message.
    fn require_category(&self, id: i64) -> Result<()> {
        self.conn.query_row(
            "SELECT 1 FROM categories WHERE id = ?1",
            params![id],
            |_| Ok(()),
        )?;
        Ok(())
    }

    /// All categorization rules in matching order: lowest priority first,
    /// ties broken by lower id (roadmap item 17) — the order
    /// [`crate::core::categorize`] relies on, and the arm order the
    /// backfill's CASE mirrors.
    pub fn list_categorization_rules(&self) -> Result<Vec<CategorizationRule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, priority, app_pattern, process_pattern, title_pattern, category_id
             FROM categorization_rules ORDER BY priority, id",
        )?;
        let mut rules = Vec::new();
        for row in stmt.query_map([], |row| {
            Ok(CategorizationRule {
                id: row.get(0)?,
                priority: row.get(1)?,
                app_pattern: row.get(2)?,
                process_pattern: row.get(3)?,
                title_pattern: row.get(4)?,
                category_id: row.get(5)?,
            })
        })? {
            rules.push(row?);
        }
        Ok(rules)
    }

    /// Validates a rule's shape and its target category, returning a
    /// friendly boxed error when either is wrong.
    ///
    /// A rule with every pattern blank would match everything and is
    /// rejected: an accidental catch-all would silently re-categorize the
    /// whole history on the next backfill. The category check is a COUNT
    /// pre-check, never a foreign key, for the connection-poisoning reason
    /// documented on [`migrate_v4`].
    fn validate_rule(
        &self,
        app_pattern: &str,
        process_pattern: &str,
        title_pattern: &str,
        category_id: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        if app_pattern.trim().is_empty()
            && process_pattern.trim().is_empty()
            && title_pattern.trim().is_empty()
        {
            return Err(
                "A rule needs at least one non-empty pattern (app, process path or title)".into(),
            );
        }
        let exists: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM categories WHERE id = ?1",
            params![category_id],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(format!("Category {category_id} does not exist").into());
        }
        Ok(())
    }

    /// Creates a rule and returns it. Same id strategy as
    /// [`Self::create_category`]: `MAX(id) + 1` under the single database
    /// mutex. Validation runs first, so no invalid rule is ever stored.
    pub fn create_categorization_rule(
        &self,
        priority: i32,
        app_pattern: &str,
        process_pattern: &str,
        title_pattern: &str,
        category_id: i64,
    ) -> std::result::Result<CategorizationRule, Box<dyn std::error::Error>> {
        self.validate_rule(app_pattern, process_pattern, title_pattern, category_id)?;
        let next_id: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) + 1 FROM categorization_rules",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO categorization_rules
             (id, priority, app_pattern, process_pattern, title_pattern, category_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                next_id,
                priority,
                app_pattern,
                process_pattern,
                title_pattern,
                category_id
            ],
        )?;
        info!("Created categorization rule {next_id} (priority {priority})");
        Ok(CategorizationRule {
            id: next_id,
            priority,
            app_pattern: app_pattern.to_string(),
            process_pattern: process_pattern.to_string(),
            title_pattern: title_pattern.to_string(),
            category_id,
        })
    }

    /// Updates a rule in place. Fails with
    /// [`duckdb::Error::QueryReturnedNoRows`] when `id` does not exist
    /// (which the commands map to "Rule {id} does not exist") or when
    /// validation fails.
    pub fn update_categorization_rule(
        &self,
        id: i64,
        priority: i32,
        app_pattern: &str,
        process_pattern: &str,
        title_pattern: &str,
        category_id: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_rule(id)?;
        self.validate_rule(app_pattern, process_pattern, title_pattern, category_id)?;
        self.conn.execute(
            "UPDATE categorization_rules
             SET priority = ?2, app_pattern = ?3, process_pattern = ?4,
                 title_pattern = ?5, category_id = ?6
             WHERE id = ?1",
            params![
                id,
                priority,
                app_pattern,
                process_pattern,
                title_pattern,
                category_id
            ],
        )?;
        info!("Updated categorization rule {id}");
        Ok(())
    }

    /// Deletes a rule. Fails with [`duckdb::Error::QueryReturnedNoRows`]
    /// when `id` does not exist. Entries keep whatever category the rule
    /// gave them — a rule is a matching recipe, not a live link.
    pub fn delete_categorization_rule(
        &self,
        id: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_rule(id)?;
        self.conn.execute(
            "DELETE FROM categorization_rules WHERE id = ?1",
            params![id],
        )?;
        info!("Deleted categorization rule {id}");
        Ok(())
    }

    /// Fails unless a rule with `id` exists — same pattern as
    /// [`Self::require_category`].
    fn require_rule(&self, id: i64) -> Result<()> {
        self.conn.query_row(
            "SELECT 1 FROM categorization_rules WHERE id = ?1",
            params![id],
            |_| Ok(()),
        )?;
        Ok(())
    }

    // -----------------------------------------------------------------
    // Goals (roadmap item 32)
    // -----------------------------------------------------------------

    /// All goals in id order.
    pub fn list_goals(&self) -> Result<Vec<Goal>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, scope_type, scope_value, period, target_minutes
             FROM goals ORDER BY id",
        )?;
        let mut goals = Vec::new();
        for row in stmt.query_map([], |row| {
            Ok(Goal {
                id: row.get(0)?,
                kind: row.get(1)?,
                scope_type: row.get(2)?,
                scope_value: row.get(3)?,
                period: row.get(4)?,
                target_minutes: row.get(5)?,
            })
        })? {
            goals.push(row?);
        }
        Ok(goals)
    }

    /// The human-readable scope of a goal, for duplicate errors:
    /// `app "Firefox"` or `category 4`.
    fn goal_scope_label(scope_type: &str, scope_value: &str) -> String {
        if scope_type == "app" {
            format!("app \"{scope_value}\"")
        } else {
            format!("category {scope_value}")
        }
    }

    /// Canonicalizes a goal's scope value on the way in: trims surrounding
    /// whitespace and, for category scope, re-renders the id in canonical
    /// decimal form. Without the re-render, `" +2 "` or `"002"` would pass
    /// the COUNT pre-check (Rust's parser accepts both) but be stored
    /// verbatim — escaping the string-equality duplicate pre-check (they
    /// would not equal `"2"`) and left dangling forever after
    /// [`Self::delete_category`], which deletes with the canonical
    /// `id.to_string()`. An unknown scope type falls through to trimming
    /// only; [`Self::validate_goal`] then rejects it.
    fn normalize_scope_value(
        scope_type: &str,
        scope_value: &str,
    ) -> std::result::Result<String, Box<dyn std::error::Error>> {
        let trimmed = scope_value.trim();
        if scope_type == "category" {
            let id: i64 = trimmed.parse().map_err(|_| {
                format!("Invalid category goal scope \"{trimmed}\": expected a category id")
            })?;
            return Ok(id.to_string());
        }
        Ok(trimmed.to_string())
    }

    /// Validates a goal's shape — the enums against the shared constants,
    /// the target positive, and the scope's referent — returning a friendly
    /// boxed error when any of it is wrong. Every check is a pre-check,
    /// never a DB-level failure: see [`migrate_v4`] for why a
    /// constraint-violating statement would poison the connection.
    ///
    /// `scope_value` is expected canonical (create/update run
    /// [`Self::normalize_scope_value`] first): an app goal's value is the
    /// app name and must be non-empty; a category goal's value is the
    /// category id in canonical decimal text, which must parse (a
    /// defensive re-check after normalization) **and** name an existing
    /// category — the same COUNT pre-check [`Self::validate_rule`] uses.
    fn validate_goal(
        &self,
        kind: &str,
        scope_type: &str,
        scope_value: &str,
        period: &str,
        target_minutes: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        if !GOAL_KINDS.contains(&kind) {
            return Err(format!("Invalid goal kind \"{kind}\": expected min or max").into());
        }
        if !GOAL_PERIODS.contains(&period) {
            return Err(format!("Invalid goal period \"{period}\": expected day or week").into());
        }
        if !GOAL_SCOPE_TYPES.contains(&scope_type) {
            return Err(
                format!("Invalid goal scope \"{scope_type}\": expected app or category").into(),
            );
        }
        if target_minutes <= 0 {
            return Err("Goal target must be a positive number of minutes".into());
        }
        if scope_type == "app" {
            if scope_value.is_empty() {
                return Err("An app goal needs a non-empty app name".into());
            }
        } else {
            // scope_type == "category"
            let id: i64 = scope_value.parse().map_err(|_| {
                format!("Invalid category goal scope \"{scope_value}\": expected a category id")
            })?;
            let exists: bool = self.conn.query_row(
                "SELECT COUNT(*) > 0 FROM categories WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(format!("Category {id} does not exist").into());
            }
        }
        Ok(())
    }

    /// Whether a goal with the same `(kind, scope_type, scope_value,
    /// period)` tuple already exists. `exclude_id` lets an update compare
    /// against every goal **except** itself; 0 excludes nothing because ids
    /// start at 1. The composite UNIQUE in the schema is the safety net
    /// this pre-check makes unreachable — and a DB-level violation there
    /// would poison the connection, so the pre-check is the gate.
    fn goal_exists(
        &self,
        kind: &str,
        scope_type: &str,
        scope_value: &str,
        period: &str,
        exclude_id: i64,
    ) -> Result<bool> {
        self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM goals
             WHERE kind = ?1 AND scope_type = ?2 AND scope_value = ?3
               AND period = ?4 AND (?5 = 0 OR id != ?5)",
            params![kind, scope_type, scope_value, period, exclude_id],
            |row| row.get(0),
        )
    }

    /// Creates a goal and returns it. Same id strategy as
    /// [`Self::create_category`]: `MAX(id) + 1` under the single database
    /// mutex. Validation runs first, then the duplicate pre-check, so no
    /// invalid or duplicate goal is ever stored.
    pub fn create_goal(
        &self,
        kind: &str,
        scope_type: &str,
        scope_value: &str,
        period: &str,
        target_minutes: i64,
    ) -> std::result::Result<Goal, Box<dyn std::error::Error>> {
        // Canonicalize before validating so a padded or zero-padded category
        // id ("  +2 ") is stored as "2" and cannot escape the duplicate
        // pre-check or the delete_category cleanup.
        let scope_value = Self::normalize_scope_value(scope_type, scope_value)?;
        self.validate_goal(kind, scope_type, &scope_value, period, target_minutes)?;
        if self.goal_exists(kind, scope_type, &scope_value, period, 0)? {
            return Err(format!(
                "A {kind} {period} goal for {} already exists",
                Self::goal_scope_label(scope_type, &scope_value)
            )
            .into());
        }
        let next_id: i64 =
            self.conn
                .query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM goals", [], |row| {
                    row.get(0)
                })?;
        // `created_at` is bound explicitly rather than left to the column
        // DEFAULT: `Utc::now()` is the same UTC instant the rest of the
        // crate stores, and the value is then fixed at insert time — the
        // streak walk-back (roadmap item 33) depends on it being the moment
        // the goal came into existence, not a re-evaluation at read time.
        // [`Self::update_goal`] never touches the column, so an edit keeps
        // the original creation moment.
        self.conn.execute(
            "INSERT INTO goals (id, kind, scope_type, scope_value, period, target_minutes, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                next_id,
                kind,
                scope_type,
                scope_value,
                period,
                target_minutes,
                Utc::now()
            ],
        )?;
        info!(
            "Created goal {next_id} ({kind} {period} for {}, {target_minutes} min)",
            Self::goal_scope_label(scope_type, &scope_value)
        );
        Ok(Goal {
            id: next_id,
            kind: kind.to_string(),
            scope_type: scope_type.to_string(),
            scope_value,
            period: period.to_string(),
            target_minutes,
        })
    }

    /// Updates a goal in place. Fails with
    /// [`duckdb::Error::QueryReturnedNoRows`] when `id` does not exist
    /// (which the commands map to "Goal {id} does not exist"), when
    /// validation fails, or when the new shape would duplicate another
    /// goal.
    pub fn update_goal(
        &self,
        id: i64,
        kind: &str,
        scope_type: &str,
        scope_value: &str,
        period: &str,
        target_minutes: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_goal(id)?;
        // Same canonicalization as create_goal, so an update cannot turn a
        // stored scope into a padded or zero-padded spelling.
        let scope_value = Self::normalize_scope_value(scope_type, scope_value)?;
        self.validate_goal(kind, scope_type, &scope_value, period, target_minutes)?;
        if self.goal_exists(kind, scope_type, &scope_value, period, id)? {
            return Err(format!(
                "A {kind} {period} goal for {} already exists",
                Self::goal_scope_label(scope_type, &scope_value)
            )
            .into());
        }
        self.conn.execute(
            "UPDATE goals
             SET kind = ?2, scope_type = ?3, scope_value = ?4,
                 period = ?5, target_minutes = ?6
             WHERE id = ?1",
            params![id, kind, scope_type, scope_value, period, target_minutes],
        )?;
        info!("Updated goal {id}");
        Ok(())
    }

    /// Deletes a goal. Fails with [`duckdb::Error::QueryReturnedNoRows`]
    /// when `id` does not exist. Recorded time is never touched — a goal
    /// is a target, not a link. Its notification claims (roadmap item 34)
    /// are deleted with it: ids are reused via `MAX(id) + 1`, and a stale
    /// claim for a reused id would suppress the new goal's first
    /// notification.
    pub fn delete_goal(&self, id: i64) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_goal(id)?;
        self.conn
            .execute("DELETE FROM goals WHERE id = ?1", params![id])?;
        self.conn.execute(
            "DELETE FROM goal_notifications WHERE goal_id = ?1",
            params![id],
        )?;
        info!("Deleted goal {id}");
        Ok(())
    }

    /// Fails unless a goal with `id` exists — same pattern as
    /// [`Self::require_category`].
    fn require_goal(&self, id: i64) -> Result<()> {
        self.conn
            .query_row("SELECT 1 FROM goals WHERE id = ?1", params![id], |_| Ok(()))?;
        Ok(())
    }

    // -----------------------------------------------------------------
    // Goal progress, history and streaks (roadmap item 33)
    // -----------------------------------------------------------------

    /// The fixed lengths of the two goal periods, in milliseconds. The
    /// calendar *anchors* (which midnight starts today, which Monday starts
    /// the week) are computed by the client and passed in — exactly like the
    /// weekly report's client-computed day starts — so only the *lengths*
    /// are backend constants. Day goals always span 24 h of absolute time:
    /// a DST-shortened or stretched local day would make "one day of goal
    /// time" mean different amounts on different days.
    const DAY_MS: i64 = 86_400_000;
    const WEEK_MS: i64 = 7 * 86_400_000;

    /// How far back the streak walk in [`Self::goal_streak`] may go: 1,000
    /// periods — ~2.7 years of days, ~19 years of weeks. Each step is a
    /// query under the global mutex, so an absurdly ancient `created_at`
    /// (only reachable through a hand-edited database — the app stamps
    /// real ones, and the table cannot predate the install) must not be
    /// able to hold the walk for millions of steps. No legitimate streak
    /// comes near the cap: it would take an unbroken ~2.7-year daily
    /// streak, and the app is younger than the cap at any point on this
    /// roadmap's horizon.
    const MAX_STREAK_PERIODS: i64 = 1_000;

    /// Whether one period counts toward a goal's streak: a `"min"` goal
    /// counts periods that **met** the target (`minutes_ms >= target_ms`),
    /// a `"max"` goal counts periods that stayed **under** the limit
    /// (`minutes_ms < target_ms`). Spending exactly the limit *hits* the
    /// target, so for a `"max"` goal that period does not count.
    fn period_counts(kind: &str, minutes_ms: i64, target_ms: i64) -> bool {
        if kind == "min" {
            minutes_ms >= target_ms
        } else {
            minutes_ms < target_ms
        }
    }

    /// Pure streak counter (roadmap item 33) — the whole counting rule in
    /// one place, so it can be unit-tested on synthetic data without a
    /// database. `current_counts` / `current_complete` describe the period
    /// containing `now`; `past_counts` holds earlier periods, newest first,
    /// and is always a run of `true`s (the walk in [`Self::goal_streak`]
    /// stops at the first period that did not count).
    ///
    /// The grace rule: an **in-progress** period that has not counted yet
    /// neither adds to the streak nor breaks it — the period is not over,
    /// so it can still count. A **completed** period that did not count
    /// breaks the streak and resets it to 0. An in-progress period that
    /// already counts starts the streak at 1.
    fn current_streak(current_counts: bool, current_complete: bool, past_counts: &[bool]) -> i64 {
        if current_complete && !current_counts {
            return 0;
        }
        let mut streak = i64::from(current_counts);
        for &counts in past_counts {
            if !counts {
                break;
            }
            streak += 1;
        }
        streak
    }

    /// `[start, start + length)` of a goal's current period: the day window
    /// for `"day"` goals, the week window for `"week"` goals. An unknown
    /// period — only reachable through a hand-edited database, since
    /// creation and update validate against [`GOAL_PERIODS`] — is treated
    /// as a day, so one corrupt goal degrades instead of failing the whole
    /// list.
    fn goal_period_window(period: &str, day_start_ms: i64, week_start_ms: i64) -> (i64, i64) {
        if period == "week" {
            (week_start_ms, Self::WEEK_MS)
        } else {
            (day_start_ms, Self::DAY_MS)
        }
    }

    /// Validates the client-computed windows: `week_start_ms` must start a
    /// week that **contains** `day_start_ms` — the same Monday-first week
    /// the weekly report is built on. The containment check is what keeps
    /// one call able to answer for both goal kinds; a week that did not
    /// contain the day would silently mix two weeks' data.
    fn validate_progress_windows(
        day_start_ms: i64,
        week_start_ms: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        if week_start_ms > day_start_ms || day_start_ms >= week_start_ms + Self::WEEK_MS {
            return Err(format!(
                "day_start_ms {day_start_ms} is not inside the week starting {week_start_ms}"
            )
            .into());
        }
        Ok(())
    }

    /// Rejects client-supplied anchors (day / week / now, in ms) whose
    /// fixed-step arithmetic — `anchor + DAY_MS` / `+ WEEK_MS`, or the
    /// streak walk's `cursor - period_len` — would wrap `i64`: silent in
    /// release, panic in debug. The ±9e15 ms (~±285,000 years) bound
    /// leaves a factor of ~1000 of headroom under `i64` for every such
    /// step, while no legitimate anchor comes within a factor of ~5,000
    /// of it (the current era sits at ~1.8e12). Hand-crafted IPC extremes
    /// become friendly errors instead of overflow.
    fn validate_anchor_range(
        anchor_ms: i64,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        const MAX_ANCHOR_MS: i64 = 9_000_000_000_000_000;
        if !(-MAX_ANCHOR_MS..=MAX_ANCHOR_MS).contains(&anchor_ms) {
            return Err(format!("anchor {anchor_ms} ms is outside the supported range").into());
        }
        Ok(())
    }

    /// Tracked milliseconds in a goal's scope within `[window_start_ms,
    /// window_end_ms)` — the same LEAST/GREATEST clipping and half-open
    /// window as [`Self::get_grouped_entry`], with the tracked-time
    /// predicate of `category_breakdown` (`is_idle = 0 OR
    /// is_audio_playing = 1`): idle time counts only while audio plays.
    ///
    /// The scope predicate is exact on purpose: an app goal matches
    /// `app_name` by full, case-sensitive equality — the value the collector
    /// records — and a category goal matches `category_id`, which survives
    /// renames. A category scope that does not parse, or a scope type
    /// outside [`GOAL_SCOPE_TYPES`], can only come from a hand-edited
    /// database (creation and update normalize and validate); such a goal
    /// contributes **0 minutes** with a debug log instead of failing — one
    /// corrupt goal must not take down the whole progress list.
    fn goal_scope_minutes(
        &self,
        scope_type: &str,
        scope_value: &str,
        window_start_ms: i64,
        window_end_ms: i64,
    ) -> Result<i64, Box<dyn std::error::Error>> {
        if window_start_ms >= window_end_ms {
            return Ok(0);
        }
        let base = "SELECT COALESCE(SUM(LEAST(epoch_ms(end_time), ?) - GREATEST(epoch_ms(start_time), ?)), 0) \
            FROM activityRecords \
            WHERE epoch_ms(start_time) < ? AND epoch_ms(end_time) > ? \
                AND (is_idle = 0 OR is_audio_playing = 1)";

        if scope_type == "category" {
            // The parsed id is bound, not the raw text, so even a
            // hand-edited "002" or "+2" matches category 2's rows.
            let id: i64 = match scope_value.parse() {
                Ok(id) => id,
                Err(_) => {
                    debug!(
                        "Goal category scope \"{scope_value}\" does not parse; counting 0 minutes"
                    );
                    return Ok(0);
                }
            };
            let sql = format!("{base} AND category_id = ?");
            let mut stmt = self.conn.prepare(&sql)?;
            let minutes: i64 = stmt.query_row(
                params![
                    window_end_ms,
                    window_start_ms,
                    window_end_ms,
                    window_start_ms,
                    id
                ],
                |row| row.get(0),
            )?;
            Ok(minutes)
        } else if scope_type == "app" {
            let sql = format!("{base} AND app_name = ?");
            let mut stmt = self.conn.prepare(&sql)?;
            let minutes: i64 = stmt.query_row(
                params![
                    window_end_ms,
                    window_start_ms,
                    window_end_ms,
                    window_start_ms,
                    scope_value
                ],
                |row| row.get(0),
            )?;
            Ok(minutes)
        } else {
            debug!(
                "Goal scope type \"{scope_type}\" is neither app nor category; counting 0 minutes"
            );
            Ok(0)
        }
    }

    /// Roadmap item 33: the progress of **every** goal against its current
    /// period, in id order. `day_start_ms` / `week_start_ms` are the
    /// client-computed anchors of today and of this week's Monday; day
    /// goals are measured over `[day_start_ms, day_start_ms + 24 h)` and
    /// week goals over `[week_start_ms, week_start_ms + 7 d)`. Item 34's
    /// notification trigger reuses this — one definition of "how far the
    /// goal has come".
    pub fn get_goal_progress(
        &self,
        day_start_ms: i64,
        week_start_ms: i64,
    ) -> std::result::Result<Vec<GoalProgress>, Box<dyn std::error::Error>> {
        Self::validate_anchor_range(day_start_ms)?;
        Self::validate_anchor_range(week_start_ms)?;
        Self::validate_progress_windows(day_start_ms, week_start_ms)?;
        let goals = self.list_goals()?;
        let mut progress = Vec::with_capacity(goals.len());
        for goal in goals {
            let (start_ms, length_ms) =
                Self::goal_period_window(&goal.period, day_start_ms, week_start_ms);
            let current_ms = self.goal_scope_minutes(
                &goal.scope_type,
                &goal.scope_value,
                start_ms,
                start_ms + length_ms,
            )?;
            // Saturating: a hand-edited target near i64::MAX must not panic
            // the debug build. A saturated target is simply unreachable,
            // which is the honest reading of an absurd goal.
            let target_ms = goal.target_minutes.saturating_mul(60_000);
            progress.push(GoalProgress {
                reached: current_ms >= target_ms,
                goal,
                current_ms,
            });
        }
        Ok(progress)
    }

    /// Roadmap item 33: one point per requested day — the tracked ms in
    /// the goal's scope within `[day_start, day_start + 24 h)`. Always
    /// per-day for **both** goal kinds: a weekly goal's history is the
    /// daily contributions that add up to its week. Points come back in
    /// the order of `day_starts`, which the client owns (like the weekly
    /// report's day starts); an empty list yields an empty history. A
    /// missing goal fails with [`duckdb::Error::QueryReturnedNoRows`],
    /// which the command layer maps to "Goal {id} does not exist".
    pub fn get_goal_history(
        &self,
        id: i64,
        day_starts: &[i64],
    ) -> std::result::Result<Vec<GoalHistoryPoint>, Box<dyn std::error::Error>> {
        // require_goal first: a missing id must fail before any day is
        // computed, and the failure is the NoRows the commands already map.
        self.require_goal(id)?;
        if day_starts.is_empty() {
            return Ok(Vec::new());
        }
        for &day_start_ms in day_starts {
            Self::validate_anchor_range(day_start_ms)?;
        }
        let (scope_type, scope_value): (String, String) = self.conn.query_row(
            "SELECT scope_type, scope_value FROM goals WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut points = Vec::with_capacity(day_starts.len());
        for &day_start_ms in day_starts {
            let total_ms = self.goal_scope_minutes(
                &scope_type,
                &scope_value,
                day_start_ms,
                day_start_ms + Self::DAY_MS,
            )?;
            points.push(GoalHistoryPoint {
                day_start_ms,
                total_ms,
            });
        }
        Ok(points)
    }

    /// Roadmap item 33: the current streak of **every** goal, in id order.
    /// Besides the progress windows, `now_ms` anchors "the present": it
    /// must lie inside today's window **and** inside this week's window.
    /// The second check is not implied by the first — a `day_start_ms`
    /// late on Sunday lets `now_ms` run past `week_start_ms + 7 d`, and
    /// week goals would then be measured against a *completed* week,
    /// resetting every streak on an inconsistent anchor. Both bounds are
    /// rejected with friendly errors. A day goal's current period is
    /// `[day_start_ms, day_start_ms + 24 h)`, a week goal's is
    /// `[week_start_ms, week_start_ms + 7 d)`; because `now_ms` is inside
    /// the current period, that period is always **in progress** here —
    /// the completed-period branch of [`Self::current_streak`] covers the
    /// general rule and is unit-tested directly.
    pub fn get_goal_streaks(
        &self,
        day_start_ms: i64,
        week_start_ms: i64,
        now_ms: i64,
    ) -> std::result::Result<Vec<GoalStreak>, Box<dyn std::error::Error>> {
        Self::validate_anchor_range(day_start_ms)?;
        Self::validate_anchor_range(week_start_ms)?;
        Self::validate_anchor_range(now_ms)?;
        Self::validate_progress_windows(day_start_ms, week_start_ms)?;
        if now_ms < day_start_ms || now_ms >= day_start_ms + Self::DAY_MS {
            return Err(
                format!("now_ms {now_ms} is not inside the day starting {day_start_ms}").into(),
            );
        }
        if now_ms >= week_start_ms + Self::WEEK_MS {
            return Err(
                format!("now_ms {now_ms} is not inside the week starting {week_start_ms}").into(),
            );
        }
        let goals = self.list_goals()?;
        let mut streaks = Vec::with_capacity(goals.len());
        for goal in goals {
            let current_streak = self.goal_streak(&goal, day_start_ms, week_start_ms, now_ms)?;
            streaks.push(GoalStreak {
                goal_id: goal.id,
                current_streak,
            });
        }
        Ok(streaks)
    }

    /// The walk behind [`Self::get_goal_streaks`]: whether the current
    /// period counts, whether it is over, and how many earlier periods
    /// counted consecutively — fed to the pure [`Self::current_streak`].
    ///
    /// The walk goes back in fixed [`Self::DAY_MS`] / [`Self::WEEK_MS`]
    /// steps from the current period's start. That is DST-approximate: on
    /// the rare day a 24 h step crosses a clock change, a window boundary
    /// sits an hour off local midnight, so an entry in that one-hour sliver
    /// could shift between two periods. Accepted — the alternative is
    /// per-period calendar math the backend deliberately does not own.
    ///
    /// The walk stops at the first period that did not count **and** at the
    /// goal's creation ([`Self::WEEK_MS`]-independent): periods that ended
    /// at or before `created_at` never counted toward this goal, which is
    /// what keeps a `"max"` goal's streak from inflating over the quiet
    /// pre-creation days that look identical to kept limits. The period
    /// straddling creation counts with all its recorded minutes — the goal
    /// applies to the period, `created_at` only caps how far back the walk
    /// goes.
    ///
    /// A `created_at` that is NULL (only a hand-edited database produces
    /// one) degrades the walk to the current period alone — the streak
    /// answers from what is verifiable now instead of failing the whole
    /// list; an absurdly ancient one is cut off at
    /// [`Self::MAX_STREAK_PERIODS`] steps, so neither shape can fail the
    /// call nor hold the mutex for an unbounded walk.
    fn goal_streak(
        &self,
        goal: &Goal,
        day_start_ms: i64,
        week_start_ms: i64,
        now_ms: i64,
    ) -> std::result::Result<i64, Box<dyn std::error::Error>> {
        let (period_start_ms, period_len_ms) =
            Self::goal_period_window(&goal.period, day_start_ms, week_start_ms);
        let period_end_ms = period_start_ms + period_len_ms;
        let target_ms = goal.target_minutes.saturating_mul(60_000);

        // `Option`: a NULL `created_at` degrades the walk instead of
        // failing the whole streak list — the same degrade-don't-fail
        // contract the corrupt scope paths keep. A missing goal row still
        // propagates (it cannot happen under the mutex, but failing
        // loudly is the honest read).
        let created_at_ms: Option<i64> = self.conn.query_row(
            "SELECT epoch_ms(created_at) FROM goals WHERE id = ?1",
            params![goal.id],
            |row| row.get::<_, Option<i64>>(0),
        )?;

        let current_counts = Self::period_counts(
            &goal.kind,
            self.goal_scope_minutes(
                &goal.scope_type,
                &goal.scope_value,
                period_start_ms,
                period_end_ms,
            )?,
            target_ms,
        );
        let current_complete = period_end_ms <= now_ms;

        let mut past_counts = Vec::new();
        if let Some(created_at_ms) = created_at_ms {
            let mut cursor_ms = period_start_ms - period_len_ms;
            let mut periods_walked = 0;
            while periods_walked < Self::MAX_STREAK_PERIODS
                && cursor_ms + period_len_ms > created_at_ms
            {
                let counts = Self::period_counts(
                    &goal.kind,
                    self.goal_scope_minutes(
                        &goal.scope_type,
                        &goal.scope_value,
                        cursor_ms,
                        cursor_ms + period_len_ms,
                    )?,
                    target_ms,
                );
                if !counts {
                    break;
                }
                past_counts.push(true);
                cursor_ms -= period_len_ms;
                periods_walked += 1;
            }
        }
        Ok(Self::current_streak(
            current_counts,
            current_complete,
            &past_counts,
        ))
    }

    // -----------------------------------------------------------------
    // Goal notifications (roadmap item 34)
    // -----------------------------------------------------------------

    /// Claims the notification for `goal_id` in the period starting at
    /// `period_start_ms`. Returns `true` when no claim row existed and one
    /// was inserted — the caller should notify — and `false` when the claim
    /// already existed (this period was already notified). The
    /// check-then-insert runs under the single database mutex like every
    /// other write, and the collector task is the only caller, so two
    /// writers can never claim the same `(goal, period)`.
    ///
    /// At-most-once by design: the claim is recorded **before** the OS is
    /// asked to show anything, so a failed `show()` is logged and not
    /// retried — a duplicate toast on the next tick would be worse than a
    /// single missed one.
    pub fn claim_goal_notification(&self, goal_id: i64, period_start_ms: i64) -> Result<bool> {
        let claimed: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM goal_notifications WHERE goal_id = ?1 AND period_start_ms = ?2",
            params![goal_id, period_start_ms],
            |row| row.get(0),
        )?;
        if claimed {
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO goal_notifications (goal_id, period_start_ms, notified_at) VALUES (?1, ?2, ?3)",
            params![goal_id, period_start_ms, Utc::now()],
        )?;
        Ok(true)
    }

    /// Roadmap item 34: the name of the category with `id`, or `None` when
    /// no such category exists (deleted between the goal's creation and
    /// the notification check — the collector then falls back to a generic
    /// label instead of failing the notification).
    pub fn category_name(&self, id: i64) -> Result<Option<String>> {
        match self.conn.query_row(
            "SELECT name FROM categories WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        ) {
            Ok(name) => Ok(Some(name)),
            Err(duckdb::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    // -----------------------------------------------------------------
    // Daily summary (roadmap item 37)
    // -----------------------------------------------------------------

    /// Claims the daily summary for the day starting at `day_start_ms`.
    /// Same at-most-once contract as [`Self::claim_goal_notification`]:
    /// `true` when the claim is new (notify) and `false` when it already
    /// existed (stay quiet), the check-then-insert runs under the single
    /// database mutex, and the claim is recorded **before** the OS is
    /// asked to show anything — a failed `show()` is logged and never
    /// retried, because a duplicate toast on the next tick would be worse
    /// than a single missed one.
    ///
    /// The day anchor comes from the collector's local-midnight calendar
    /// math (the same DST-tolerant resolution the goal windows use), so
    /// the key is opaque epoch-ms here, exactly like a goal period anchor.
    pub fn claim_daily_summary(&self, day_start_ms: i64) -> Result<bool> {
        let claimed: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM daily_summaries WHERE day_start_ms = ?1",
            params![day_start_ms],
            |row| row.get(0),
        )?;
        if claimed {
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO daily_summaries (day_start_ms, notified_at) VALUES (?1, ?2)",
            params![day_start_ms, Utc::now()],
        )?;
        Ok(true)
    }

    /// Roadmap item 17: applies the stored rules to every existing row and
    /// returns how many rows changed category.
    ///
    /// Implemented as one set-based statement whose CASE arms mirror
    /// [`crate::core::categorize`] — first arm wins, arms in `(priority,
    /// id)` order (the order [`Self::list_categorization_rules`] returns) —
    /// so the backfill and the insert path cannot drift apart. Each field
    /// test is `lower(<column>) LIKE ? ESCAPE '!'` with the pattern trimmed,
    /// lowercased and wrapped in `%…%`, LIKE metacharacters escaped so user
    /// patterns are matched **literally** (exactly what `pattern_matches`
    /// does with `contains`). User data only ever reaches the database as
    /// bound parameters; only fixed column names and the rule count are
    /// interpolated into the statement text.
    ///
    /// Idempotent: unmatched rows keep their current category (the CASE's
    /// ELSE arm), and a second run changes nothing. The count is taken with
    /// a preceding SELECT over the same expression, because DuckDB's
    /// UPDATE row count cannot distinguish changed from untouched rows.
    pub fn backfill_categorization(&self) -> Result<usize> {
        let rules = self.list_categorization_rules()?;
        if rules.is_empty() {
            return Ok(0);
        }
        let mut arms = Vec::new();
        let mut values: Vec<duckdb::types::Value> = Vec::new();
        for rule in &rules {
            let mut conjuncts: Vec<String> = Vec::new();
            for (column, pattern) in [
                ("app_name", &rule.app_pattern),
                ("process_path", &rule.process_pattern),
                ("title", &rule.title_pattern),
            ] {
                let trimmed = pattern.trim();
                if trimmed.is_empty() {
                    // Blank = unconstrained, same as `pattern_matches`.
                    continue;
                }
                // Lowercased in Rust here and in DuckDB via `lower(column)`;
                // the two engines can disagree on a handful of exotic
                // characters (e.g. 'İ'), an accepted nit — the agreement test
                // pins ASCII behaviour and real patterns are app/window names.
                values.push(duckdb::types::Value::Text(format!(
                    "%{}%",
                    escape_like_pattern(&trimmed.to_lowercase())
                )));
                conjuncts.push(format!("lower({column}) LIKE ? ESCAPE '!'"));
            }
            let condition = if conjuncts.is_empty() {
                // All blank: unreachable through the API (validation
                // rejects it) but handled so a hand-written row behaves
                // like the permissive matcher.
                "TRUE".to_string()
            } else {
                conjuncts.join(" AND ")
            };
            values.push(duckdb::types::Value::BigInt(rule.category_id));
            arms.push(format!("WHEN ({condition}) THEN ?"));
        }
        let case_expr = format!("CASE {} ELSE category_id END", arms.join(" "));
        let refs: Vec<&dyn duckdb::types::ToSql> = values
            .iter()
            .map(|value| value as &dyn duckdb::types::ToSql)
            .collect();
        let changed: i64 = self.conn.query_row(
            &format!(
                "SELECT COUNT(*) FROM activityRecords WHERE {case_expr} IS DISTINCT FROM category_id"
            ),
            refs.as_slice(),
            |row| row.get(0),
        )?;
        if changed > 0 {
            self.conn.execute(
                &format!("UPDATE activityRecords SET category_id = {case_expr}"),
                refs.as_slice(),
            )?;
        }
        info!("Backfill applied rules to {changed} existing rows");
        Ok(changed as usize)
    }

    // ------------------------------------------------------------------
    // Projects, tags and their many-to-many links (roadmap item 19)
    // ------------------------------------------------------------------
    //
    // The four link tables (`entry_projects`, `entry_tags`,
    // `category_projects`, `category_tags`) deliberately carry **no
    // primary keys and no foreign keys**: on this DuckDB build a failed
    // constraint statement poisons the connection (see `create_category`),
    // and every integrity rule is therefore a COUNT pre-check before the
    // write. Ids *are* reused — `MAX(id)+1` reassigns them once a table
    // empties — so a link can never silently point at a different entity
    // after a delete-and-recreate only because every deletion path removes
    // the deleted entity's link rows first (see `delete_project`,
    // `delete_tag`, `delete_category` and the entry-deletion paths).
    //
    // In the `set_links`/`linked_ids` helpers below only internal
    // constants (table and column names chosen at each call site) are
    // interpolated into the statement text; all ids are bound parameters.

    /// All projects ordered by id.
    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name FROM projects ORDER BY id")?;
        let mut projects = Vec::new();
        for row in stmt.query_map([], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })? {
            projects.push(row?);
        }
        Ok(projects)
    }

    /// All tags ordered by id.
    pub fn list_tags(&self) -> Result<Vec<Tag>> {
        let mut stmt = self.conn.prepare("SELECT id, name FROM tags ORDER BY id")?;
        let mut tags = Vec::new();
        for row in stmt.query_map([], |row| {
            Ok(Tag {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })? {
            tags.push(row?);
        }
        Ok(tags)
    }

    /// Creates a project and returns it. Same pre-check discipline as
    /// `create_category`: a duplicate name is rejected by an explicit
    /// COUNT before the write, and the id is the next free one
    /// (`MAX(id)+1`, race-free under the database mutex).
    pub fn create_project(
        &self,
        name: &str,
    ) -> std::result::Result<Project, Box<dyn std::error::Error>> {
        let taken: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM projects WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        if taken {
            return Err(format!("Project name \"{name}\" is already in use").into());
        }
        let next_id: i64 =
            self.conn
                .query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM projects", [], |row| {
                    row.get(0)
                })?;
        self.conn.execute(
            "INSERT INTO projects (id, name) VALUES (?1, ?2)",
            params![next_id, name],
        )?;
        info!("Created project {next_id} ({name})");
        Ok(Project {
            id: next_id,
            name: name.to_string(),
        })
    }

    /// Creates a tag and returns it — same discipline as `create_project`.
    pub fn create_tag(&self, name: &str) -> std::result::Result<Tag, Box<dyn std::error::Error>> {
        let taken: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM tags WHERE name = ?1",
            params![name],
            |row| row.get(0),
        )?;
        if taken {
            return Err(format!("Tag name \"{name}\" is already in use").into());
        }
        let next_id: i64 =
            self.conn
                .query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM tags", [], |row| {
                    row.get(0)
                })?;
        self.conn.execute(
            "INSERT INTO tags (id, name) VALUES (?1, ?2)",
            params![next_id, name],
        )?;
        info!("Created tag {next_id} ({name})");
        Ok(Tag {
            id: next_id,
            name: name.to_string(),
        })
    }

    /// Renames a project. Fails with
    /// [`duckdb::Error::QueryReturnedNoRows`] when `id` does not exist
    /// (the commands map that to "Project {id} does not exist"), and when
    /// **another** project already uses `name` (COUNT pre-check, see
    /// `create_project`). Renaming to its own current name is not a
    /// conflict. The links survive the rename untouched.
    pub fn update_project(
        &self,
        id: i64,
        name: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_project(id)?;
        let taken: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM projects WHERE name = ?1 AND id != ?2",
            params![name, id],
            |row| row.get(0),
        )?;
        if taken {
            return Err(format!("Project name \"{name}\" is already in use").into());
        }
        self.conn.execute(
            "UPDATE projects SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        info!("Updated project {id} ({name})");
        Ok(())
    }

    /// Renames a tag — same discipline as `update_project`.
    pub fn update_tag(
        &self,
        id: i64,
        name: &str,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_tag(id)?;
        let taken: bool = self.conn.query_row(
            "SELECT COUNT(*) > 0 FROM tags WHERE name = ?1 AND id != ?2",
            params![name, id],
            |row| row.get(0),
        )?;
        if taken {
            return Err(format!("Tag name \"{name}\" is already in use").into());
        }
        self.conn
            .execute("UPDATE tags SET name = ?2 WHERE id = ?1", params![id, name])?;
        info!("Updated tag {id} ({name})");
        Ok(())
    }

    /// Deletes a project and every link pointing at it — both
    /// `entry_projects` and `category_projects` rows. Entries and
    /// categories survive — deleting a project must never delete recorded
    /// time, the same rule as deleting a category. The category-side
    /// cleanup is not optional: project ids are reused via `MAX(id)+1`
    /// once the table empties, so a dangling `category_projects` row
    /// would silently re-link the category to the next project that
    /// happens to get the old id. Fails with
    /// [`duckdb::Error::QueryReturnedNoRows`] when `id` does not exist.
    pub fn delete_project(&self, id: i64) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_project(id)?;
        self.conn.execute(
            "DELETE FROM entry_projects WHERE project_id = ?1",
            params![id],
        )?;
        self.conn.execute(
            "DELETE FROM category_projects WHERE project_id = ?1",
            params![id],
        )?;
        self.conn
            .execute("DELETE FROM projects WHERE id = ?1", params![id])?;
        info!("Deleted project {id}");
        Ok(())
    }

    /// Deletes a tag and every link pointing at it — both `entry_tags`
    /// and `category_tags` rows. Entries and categories survive.
    pub fn delete_tag(&self, id: i64) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_tag(id)?;
        self.conn
            .execute("DELETE FROM entry_tags WHERE tag_id = ?1", params![id])?;
        self.conn
            .execute("DELETE FROM category_tags WHERE tag_id = ?1", params![id])?;
        self.conn
            .execute("DELETE FROM tags WHERE id = ?1", params![id])?;
        info!("Deleted tag {id}");
        Ok(())
    }

    /// Replaces the **complete** set of links from one owner to the given
    /// targets (full-set-replace semantics): the owner's current links are
    /// dropped and exactly `target_ids` are inserted, de-duplicated and
    /// in first-seen order. An empty `target_ids` clears the owner's links.
    ///
    /// Every target is COUNT pre-checked before any write — an unknown id
    /// fails with a friendly "… id N does not exist" error and leaves the
    /// owner's existing links intact, never poisoning the connection (the
    /// tables have no FKs on purpose, see the section header). The owner's
    /// existence is the caller's job (`set_entry_*`/`set_category_*` call
    /// `require_entry`/`require_category` first).
    fn set_links(
        &self,
        link_table: &str,
        owner_col: &str,
        target_col: &str,
        target_table: &str,
        owner_id: i64,
        target_ids: &[i64],
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let mut unique: Vec<i64> = Vec::new();
        for &id in target_ids {
            if !unique.contains(&id) {
                unique.push(id);
            }
        }
        for &id in &unique {
            let exists: bool = self.conn.query_row(
                &format!("SELECT COUNT(*) > 0 FROM {target_table} WHERE id = ?1"),
                params![id],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(format!("{target_table} id {id} does not exist").into());
            }
        }
        self.conn.execute(
            &format!("DELETE FROM {link_table} WHERE {owner_col} = ?1"),
            params![owner_id],
        )?;
        for &id in &unique {
            self.conn.execute(
                &format!("INSERT INTO {link_table} ({owner_col}, {target_col}) VALUES (?1, ?2)"),
                params![owner_id, id],
            )?;
        }
        Ok(())
    }

    /// All target ids currently linked to one owner, ordered by target id.
    fn linked_ids(
        &self,
        link_table: &str,
        owner_col: &str,
        owner_id: i64,
        target_col: &str,
    ) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {target_col} FROM {link_table} WHERE {owner_col} = ?1
             ORDER BY {target_col}"
        ))?;
        let mut ids = Vec::new();
        for row in stmt.query_map(params![owner_id], |row| row.get(0))? {
            ids.push(row?);
        }
        Ok(ids)
    }

    /// Sets an entry's projects to exactly `project_ids` (see `set_links`).
    /// Fails with [`duckdb::Error::QueryReturnedNoRows`] when the entry
    /// does not exist.
    pub fn set_entry_projects(
        &self,
        entry_id: i64,
        project_ids: &[i64],
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_entry(entry_id)?;
        self.set_links(
            "entry_projects",
            "entry_id",
            "project_id",
            "projects",
            entry_id,
            project_ids,
        )
    }

    /// Sets an entry's tags to exactly `tag_ids` (see `set_links`).
    pub fn set_entry_tags(
        &self,
        entry_id: i64,
        tag_ids: &[i64],
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_entry(entry_id)?;
        self.set_links(
            "entry_tags",
            "entry_id",
            "tag_id",
            "tags",
            entry_id,
            tag_ids,
        )
    }

    /// Sets a category's projects to exactly `project_ids` (see
    /// `set_links`). Fails with [`duckdb::Error::QueryReturnedNoRows`]
    /// when the category does not exist.
    pub fn set_category_projects(
        &self,
        category_id: i64,
        project_ids: &[i64],
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_category(category_id)?;
        self.set_links(
            "category_projects",
            "category_id",
            "project_id",
            "projects",
            category_id,
            project_ids,
        )
    }

    /// Sets a category's tags to exactly `tag_ids` (see `set_links`).
    pub fn set_category_tags(
        &self,
        category_id: i64,
        tag_ids: &[i64],
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.require_category(category_id)?;
        self.set_links(
            "category_tags",
            "category_id",
            "tag_id",
            "tags",
            category_id,
            tag_ids,
        )
    }

    /// An entry's projects, in id order. The link table is filtered
    /// against the full project list in Rust rather than with a dynamic
    /// IN clause: both tables are tiny (a personal tracker's worth of
    /// rows), and it keeps the SQL fixed-text.
    pub fn list_entry_projects(&self, entry_id: i64) -> Result<Vec<Project>> {
        self.require_entry(entry_id)?;
        let ids = self.linked_ids("entry_projects", "entry_id", entry_id, "project_id")?;
        Ok(self
            .list_projects()?
            .into_iter()
            .filter(|project| ids.contains(&project.id))
            .collect())
    }

    /// An entry's tags, in id order — same filtering as
    /// `list_entry_projects`.
    pub fn list_entry_tags(&self, entry_id: i64) -> Result<Vec<Tag>> {
        self.require_entry(entry_id)?;
        let ids = self.linked_ids("entry_tags", "entry_id", entry_id, "tag_id")?;
        Ok(self
            .list_tags()?
            .into_iter()
            .filter(|tag| ids.contains(&tag.id))
            .collect())
    }

    /// A category's projects, in id order — same filtering as
    /// `list_entry_projects`.
    pub fn list_category_projects(&self, category_id: i64) -> Result<Vec<Project>> {
        self.require_category(category_id)?;
        let ids = self.linked_ids(
            "category_projects",
            "category_id",
            category_id,
            "project_id",
        )?;
        Ok(self
            .list_projects()?
            .into_iter()
            .filter(|project| ids.contains(&project.id))
            .collect())
    }

    /// A category's tags, in id order — same filtering as
    /// `list_entry_projects`.
    pub fn list_category_tags(&self, category_id: i64) -> Result<Vec<Tag>> {
        self.require_category(category_id)?;
        let ids = self.linked_ids("category_tags", "category_id", category_id, "tag_id")?;
        Ok(self
            .list_tags()?
            .into_iter()
            .filter(|tag| ids.contains(&tag.id))
            .collect())
    }

    /// Every entry's stable id, oldest first — the UI's handle for asking
    /// "which entries carry which tags?" (roadmap item 19). The
    /// `ActivityEntry` struct itself stays id-free on purpose: its shape
    /// is frozen by the CSV/JSON export, which builds every field by
    /// hand.
    pub fn all_entry_ids(&self) -> Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM activityRecords ORDER BY start_time, id")?;
        let mut ids = Vec::new();
        for row in stmt.query_map([], |row| row.get(0))? {
            ids.push(row?);
        }
        Ok(ids)
    }

    /// Every entry carrying `tag_id`, oldest first — the acceptance
    /// criterion "filtering by tag works". A tag with no links (or a
    /// deleted one) simply matches nothing; entries and tags survive
    /// independently of this query.
    pub fn entries_for_tag(&self, tag_id: i64) -> Result<Vec<ActivityEntry>> {
        let mut stmt = self.conn.prepare(
            "SELECT e.start_time, e.end_time, e.title, e.process_path, e.app_name,
                    e.is_idle, e.is_audio_playing
             FROM activityRecords e
             JOIN entry_tags t ON t.entry_id = e.id
             WHERE t.tag_id = ?1
             ORDER BY e.start_time",
        )?;
        let mut entries = Vec::new();
        for row in stmt.query_map(params![tag_id], |row| {
            Ok(ActivityEntry {
                start_time: row.get(0)?,
                end_time: row.get(1)?,
                title: row.get(2)?,
                process_path: PathBuf::from(row.get::<_, String>(3)?),
                app_name: row.get(4)?,
                is_idle: row.get(5)?,
                is_audio_playing: row.get(6)?,
            })
        })? {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// Fails unless an entry with `id` exists — same pattern as
    /// `require_category`.
    fn require_entry(&self, id: i64) -> Result<()> {
        self.conn.query_row(
            "SELECT 1 FROM activityRecords WHERE id = ?1",
            params![id],
            |_| Ok(()),
        )?;
        Ok(())
    }

    /// Fails unless a project with `id` exists — same pattern as
    /// `require_category`.
    fn require_project(&self, id: i64) -> Result<()> {
        self.conn
            .query_row("SELECT 1 FROM projects WHERE id = ?1", params![id], |_| {
                Ok(())
            })?;
        Ok(())
    }

    /// Fails unless a tag with `id` exists — same pattern as
    /// `require_category`.
    fn require_tag(&self, id: i64) -> Result<()> {
        self.conn
            .query_row("SELECT 1 FROM tags WHERE id = ?1", params![id], |_| Ok(()))?;
        Ok(())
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

    /// The single write chokepoint for every activity row: assigns the next
    /// free id, categorizes the entry immediately (roadmap item 17 — the
    /// stored rules are matched against the entry's app name, process path
    /// and title with [`crate::core::categorize::select_category`], and the
    /// winning rule's category is stored, NULL when nothing matches), and
    /// INSERTs with the explicit column list. The collector, the JSON
    /// import and manual entry creation (roadmap item 20) all go through
    /// here, so every path categorizes identically and differs only in the
    /// `manual` flag it sets. Returns the new row's id.
    fn write_entry(&self, entry: &ActivityEntry, manual: bool) -> Result<i64> {
        let process_path = entry.process_path.to_str().unwrap_or_default();
        let rules = self.list_categorization_rules()?;
        let category_id =
            categorize::select_category(&rules, &entry.app_name, process_path, &entry.title);
        // Stable row identity for the v6 link tables (roadmap item 19):
        // the next free id — MAX+1 over the live rows, race-free under
        // the database mutex, the same pattern as categories. Ids are
        // unique among live entries; after a delete-all the sequence
        // restarts, which is safe because every deletion path removes
        // link rows before the entries, so a recycled id can never
        // inherit links. The `MAX(id)` lookup is a scan of an unindexed
        // column on the collector's hot path — accepted for now (a
        // sequence or counter table was weighed and rejected in
        // DECISIONS.md); an index on `id` is the cheap fallback if
        // profiling ever shows it.
        let next_id: i64 = self.conn.query_row(
            "SELECT COALESCE(MAX(id), 0) + 1 FROM activityRecords",
            [],
            |row| row.get(0),
        )?;
        self.conn.execute(
            "INSERT INTO activityRecords
            (id, start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing, category_id, manual)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                next_id,
                entry.start_time,
                entry.end_time,
                entry.title,
                process_path,
                entry.app_name,
                entry.is_idle,
                entry.is_audio_playing,
                category_id,
                manual,
            ],
        )?;
        Ok(next_id)
    }

    /// Inserts one collector-recorded activity row. Roadmap item 17: the
    /// row is categorized immediately, and this is the collector's insert
    /// path, so the collector and the JSON import categorize identically.
    pub fn insert_activity_entry(&self, entry: &ActivityEntry) -> Result<()> {
        self.write_entry(entry, false)?;
        Ok(())
    }

    /// Creates a manual entry (roadmap item 20) — time the user typed in
    /// rather than time the collector observed. Returns the new row's id.
    /// The row is flagged `manual`, so the collector's latest-entry read
    /// and extend never treat it as the open session, and it is
    /// categorized exactly like a recorded row. `process_path` stays
    /// empty (a manual entry has no observed process) and the sensor
    /// flags are false — they describe what was recorded, not typed.
    /// An inverted range is a friendly error **before any write**;
    /// `start_time == end_time` stays legal (the collector itself
    /// inserts zero-length sessions).
    pub fn insert_manual_entry(
        &self,
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
        title: &str,
        app_name: &str,
    ) -> std::result::Result<i64, Box<dyn std::error::Error>> {
        if end_time < start_time {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Manual entry end time must not be before its start time",
            )
            .into());
        }
        let entry = ActivityEntry {
            start_time,
            end_time,
            title: title.to_string(),
            process_path: PathBuf::new(),
            app_name: app_name.to_string(),
            is_idle: false,
            is_audio_playing: false,
        };
        let id = self.write_entry(&entry, true)?;
        info!("Inserted manual entry {id} for {app_name:?}");
        Ok(id)
    }

    /// The newest **collector-recorded** entry: manual rows (roadmap
    /// item 20) are skipped, so the collector never extends time the user
    /// typed in, and a manual row that ends in the future can never pin
    /// `next_session_start` and push recorded rows into the future.
    /// `IS NOT TRUE` keeps a NULL flag (impossible after the v7 backfill,
    /// but cheap to defend) on the collector side.
    pub fn get_latest_entry(&self) -> Result<Option<ActivityEntry>> {
        let latest_entry = self.conn.query_row(
            "SELECT start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing
            FROM activityRecords WHERE manual IS NOT TRUE
            ORDER BY start_time DESC LIMIT 1",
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

    /// Roadmap item 36: the newest collector-recorded row, joined with its
    /// category's name and productivity level (`None` on either side when
    /// the row has no category). Same "skip manual rows" rule as
    /// [`Self::get_latest_entry`], so a hand-typed row that ends in the
    /// future can never pin the focus page's view of "what is open now".
    pub fn get_current_activity(&self) -> Result<Option<CurrentActivity>> {
        let current = self.conn.query_row(
            "SELECT r.app_name, r.is_idle, c.name, c.productivity_level
             FROM activityRecords r
             LEFT JOIN categories c ON r.category_id = c.id
             WHERE r.manual IS NOT TRUE
             ORDER BY r.start_time DESC LIMIT 1",
            [],
            |row| {
                Ok(CurrentActivity {
                    app_name: row.get(0)?,
                    is_idle: row.get(1)?,
                    category_name: row.get(2)?,
                    productivity_level: row.get(3)?,
                })
            },
        );

        match current {
            Ok(activity) => Ok(Some(activity)),
            Err(duckdb::Error::QueryReturnedNoRows) => {
                debug!("No recorded activity yet");
                Ok(None)
            }
            Err(e) => {
                warn!("Error fetching current activity: {}", e);
                Err(e)
            }
        }
    }

    /// Every recorded row, oldest first. This is the export source for
    /// roadmap item 14: chronological order matches how the CSV/JSON files
    /// are meant to be read.
    pub fn all_entries(&self) -> Result<Vec<ActivityEntry>> {
        let mut rows = self.conn.prepare(
            "SELECT start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing
            FROM activityRecords ORDER BY start_time",
        )?;
        let mut entries = Vec::new();
        for row in rows.query_map([], |row| {
            Ok(ActivityEntry {
                start_time: row.get(0)?,
                end_time: row.get(1)?,
                title: row.get(2)?,
                process_path: PathBuf::from(row.get::<_, String>(3)?),
                app_name: row.get(4)?,
                is_idle: row.get(5)?,
                is_audio_playing: row.get(6)?,
            })
        })? {
            entries.push(row?);
        }
        Ok(entries)
    }

    /// Extends the newest **collector-recorded** entry's `end_time` (and
    /// keeps its idle/audio flags in sync). Returns the number of updated
    /// rows. Manual rows are skipped in both the subquery and the outer
    /// filter (roadmap item 20): the subquery picks the newest recorded
    /// session, and the filter makes a manual row that ties or exceeds
    /// that start time impossible to extend. With no recorded rows the
    /// subquery returns NULL, which matches nothing — 0 rows, safe.
    pub fn update_latest_entry(&self, entry: &ActivityEntry) -> Result<usize> {
        let rows = self.conn.execute(
            "UPDATE activityRecords SET
            end_time = ?, is_idle = ?, is_audio_playing = ?
            WHERE manual IS NOT TRUE
              AND start_time = (SELECT MAX(start_time) FROM activityRecords
                                WHERE manual IS NOT TRUE)",
            params![entry.end_time, entry.is_idle, entry.is_audio_playing],
        )?;

        if rows == 0 {
            debug!("No rows updated, no entry found to update");
        } else {
            debug!("Updated latest entry successfully");
        }
        Ok(rows)
    }

    /// Edits one recorded or manual entry (roadmap item 20): start, end,
    /// title and app name. The `manual` flag, category, project/tag links
    /// and the sensor flags are untouched — editing corrects what the
    /// user saw, it never re-classifies the row's origin. Returns the
    /// number of updated rows (1 for an existing id). A missing id fails
    /// with `QueryReturnedNoRows`, which the command layer maps to
    /// "Entry {id} does not exist"; an inverted range is a friendly error
    /// **before any write**. `start_time == end_time` stays legal. A
    /// start time already held by another live row is rejected too —
    /// `start_time` is what the collector keys on without a tie-break.
    pub fn update_entry(
        &self,
        id: i64,
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
        title: &str,
        app_name: &str,
    ) -> std::result::Result<usize, Box<dyn std::error::Error>> {
        self.require_entry(id)?;
        if end_time < start_time {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Entry end time must not be before its start time",
            )
            .into());
        }
        // Tie guard: `start_time` identifies the row to the collector's
        // latest-entry read and extend (`MAX(start_time)` subquery, no
        // tie-break), so no other live row may hold the same value — a
        // tie would make the extend match two rows and clobber one.
        let tied: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM activityRecords WHERE start_time = ?1 AND id != ?2",
            params![start_time, id],
            |row| row.get(0),
        )?;
        if tied > 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Another entry already starts at that time; choose a different start time",
            )
            .into());
        }
        let rows = self.conn.execute(
            "UPDATE activityRecords
             SET start_time = ?, end_time = ?, title = ?, app_name = ?
             WHERE id = ?5",
            params![start_time, end_time, title, app_name, id],
        )?;
        info!("Updated activity entry {id}: {rows} row(s)");
        Ok(rows)
    }

    /// Deletes every recorded activity row. Returns the number of deleted
    /// rows. This is the "everything" mode of roadmap item 12; the UI is
    /// required to ask for an explicit confirmation before invoking it.
    pub fn delete_all_entries(&self) -> Result<usize> {
        // The link rows die with their entries (roadmap item 19): every
        // entry goes, so every entry-side link goes. The project and tag
        // entities themselves survive.
        self.conn.execute("DELETE FROM entry_projects", [])?;
        self.conn.execute("DELETE FROM entry_tags", [])?;
        let rows = self.conn.execute("DELETE FROM activityRecords", [])?;
        info!("Deleted all activity rows: {rows}");
        Ok(rows)
    }

    /// Deletes the rows whose session **starts** within
    /// `[start_time_ms, end_time_ms)` (epoch milliseconds). An empty or
    /// inverted range deletes nothing.
    ///
    /// Deletion is anchored to the row's own start: a session that began
    /// before the range and merely continues into it is kept, so a range
    /// never destroys time the user did not select (the aggregation query
    /// clips overlapping sessions across days; deletion does not).
    pub fn delete_entries_between(&self, start_time_ms: i64, end_time_ms: i64) -> Result<usize> {
        if start_time_ms >= end_time_ms {
            debug!("Empty or inverted delete range; nothing to delete");
            return Ok(0);
        }
        // Link rows are removed with the entries they point at, before the
        // entries themselves go (the subquery needs the rows to still
        // exist). Only rows whose start is inside the range are touched.
        self.conn.execute(
            "DELETE FROM entry_projects
             WHERE entry_id IN (SELECT id FROM activityRecords
                                WHERE epoch_ms(start_time) >= ? AND epoch_ms(start_time) < ?)",
            params![start_time_ms, end_time_ms],
        )?;
        self.conn.execute(
            "DELETE FROM entry_tags
             WHERE entry_id IN (SELECT id FROM activityRecords
                                WHERE epoch_ms(start_time) >= ? AND epoch_ms(start_time) < ?)",
            params![start_time_ms, end_time_ms],
        )?;
        let rows = self.conn.execute(
            "DELETE FROM activityRecords
             WHERE epoch_ms(start_time) >= ? AND epoch_ms(start_time) < ?",
            params![start_time_ms, end_time_ms],
        )?;
        info!("Deleted activity rows in range: {rows}");
        Ok(rows)
    }

    /// Deletes every row recorded for exactly one app name. The name is
    /// trimmed and matched case-sensitively (stored values are the real
    /// process names, e.g. `Spotify.exe`). An empty or blank name deletes
    /// nothing — a guard so a blank input can never become an accidental
    /// full wipe.
    pub fn delete_entries_for_app(&self, app_name: &str) -> Result<usize> {
        let app_name = app_name.trim();
        if app_name.is_empty() {
            debug!("Empty app name; nothing to delete");
            return Ok(0);
        }
        // Link rows die with the entries (roadmap item 19) — same
        // subquery-first order as `delete_entries_between`.
        self.conn.execute(
            "DELETE FROM entry_projects
             WHERE entry_id IN (SELECT id FROM activityRecords WHERE app_name = ?)",
            params![app_name],
        )?;
        self.conn.execute(
            "DELETE FROM entry_tags
             WHERE entry_id IN (SELECT id FROM activityRecords WHERE app_name = ?)",
            params![app_name],
        )?;
        let rows = self.conn.execute(
            "DELETE FROM activityRecords WHERE app_name = ?",
            params![app_name],
        )?;
        info!("Deleted activity rows for one app: {rows}");
        Ok(rows)
    }

    /// Deletes every row whose session **ended** before `cutoff`
    /// (roadmap item 13). The anchor is `end_time`, not `start_time`: a
    /// session that is still open — or was extended recently — is not old
    /// data even if it began long ago, so purging can never touch the
    /// current session. Returns the number of deleted rows.
    pub fn purge_entries_older_than(&self, cutoff: DateTime<Utc>) -> Result<usize> {
        // Link rows die with the purged entries (roadmap item 19) — same
        // subquery-first order as the other deletion paths.
        self.conn.execute(
            "DELETE FROM entry_projects
             WHERE entry_id IN (SELECT id FROM activityRecords
                                WHERE epoch_ms(end_time) < ?)",
            params![cutoff.timestamp_millis()],
        )?;
        self.conn.execute(
            "DELETE FROM entry_tags
             WHERE entry_id IN (SELECT id FROM activityRecords
                                WHERE epoch_ms(end_time) < ?)",
            params![cutoff.timestamp_millis()],
        )?;
        let rows = self.conn.execute(
            "DELETE FROM activityRecords WHERE epoch_ms(end_time) < ?",
            params![cutoff.timestamp_millis()],
        )?;
        info!("Purged activity rows ended before {cutoff}: {rows}");
        Ok(rows)
    }

    /// Purges expired rows when a retention period is configured, using the
    /// shared `retention_cutoff` rule. Both enforcement points — collector
    /// startup and after `set_settings` — call this one method, so the
    /// purge behaviour is unit-testable in a single place. The outcome is
    /// logged, never returned: a purge failure must not fail a save that
    /// already succeeded (the caller round-trips the settings document).
    pub fn purge_if_retention_configured(&self, settings: &Settings) {
        let Some(cutoff) = retention_cutoff(Utc::now(), settings.retention_days) else {
            return;
        };
        match self.purge_entries_older_than(cutoff) {
            Ok(0) => debug!("Retention purge found no expired rows"),
            Ok(rows) => info!("Retention purge removed {rows} expired rows"),
            Err(e) => error!("Retention purge failed: {e}"),
        }
    }

    /// Sessions overlapping `[start_time_ms, end_time_ms)` are aggregated by
    /// `group_by`, with each session's duration **clipped to the range**: a
    /// session crossing local midnight contributes its first part to that
    /// day's query and its remainder to the next day's, so day views stay
    /// correct across midnight, time zones and DST transitions (23-hour and
    /// 25-hour local days). The range is half-open: a session starting
    /// exactly at `end_time_ms` is excluded, one ending exactly at
    /// `start_time_ms` has zero overlap and is excluded. An empty or inverted
    /// range matches nothing.
    pub fn get_grouped_entry(
        &self,
        group_by: &str,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> std::result::Result<Vec<GroupedEntry>, Box<dyn std::error::Error>> {
        if !GROUPABLE_COLUMNS.contains(&group_by) {
            return Err(format!("Unsupported group_by column: {group_by}").into());
        }
        if start_time_ms >= end_time_ms {
            return Ok(Vec::new());
        }

        // Each overlapping session is clipped with LEAST/GREATEST; the WHERE
        // clause keeps only strictly positive overlaps (start < range end
        // AND end > range start), so clipped durations are never negative and
        // boundary-touching rows drop out.
        let sql = format!(
            "SELECT {group_by} as name, SUM(LEAST(epoch_ms(end_time), ?) - GREATEST(epoch_ms(start_time), ?)) as total_ms \
            FROM activityRecords \
            WHERE epoch_ms(start_time) < ? AND epoch_ms(end_time) > ? AND (is_idle = 0 OR is_audio_playing = 1) \
            GROUP BY {group_by} \
            ORDER BY total_ms DESC"
        );
        let mut stmt = self.conn.prepare(&sql)?;

        let mut entries = Vec::new();
        let mut rows = stmt.query(params![
            end_time_ms,
            start_time_ms,
            end_time_ms,
            start_time_ms
        ])?;

        while let Some(row) = rows.next()? {
            entries.push(GroupedEntry {
                name: row.get(0)?,
                total_ms: row.get(1)?,
            });
        }

        Ok(entries)
    }

    /// Dashboard summary for `[start_time_ms, end_time_ms)` (roadmap
    /// item 23). The split counts **all recorded time** —
    /// `active_ms + idle_ms == total_ms` holds exactly — while `top_apps`
    /// and `top_categories` reuse the tracked-time predicate of
    /// [`Self::get_grouped_entry`] (idle rows without audio excluded), so
    /// the lists match the app-usage chart. `prev_total_ms` totals the
    /// previous period of the same length, `[start - span, start)`, letting
    /// the dashboard compare today-so-far against the same elapsed window
    /// before it. Sessions are clipped to the range exactly like
    /// [`Self::get_grouped_entry`], so day views stay correct across
    /// midnight. An empty or inverted range yields zeros and empty lists.
    pub fn get_dashboard_summary(
        &self,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> Result<DashboardSummary, Box<dyn std::error::Error>> {
        if start_time_ms >= end_time_ms {
            return Ok(DashboardSummary {
                total_ms: 0,
                active_ms: 0,
                idle_ms: 0,
                prev_total_ms: 0,
                top_apps: Vec::new(),
                top_categories: Vec::new(),
            });
        }

        let (total_ms, active_ms, idle_ms) = self.time_split(start_time_ms, end_time_ms)?;
        let span = end_time_ms - start_time_ms;
        let (prev_total_ms, _, _) = self.time_split(start_time_ms - span, start_time_ms)?;

        let top_apps = self.get_grouped_entry("app_name", start_time_ms, end_time_ms)?;
        let top_categories = self.category_breakdown(start_time_ms, end_time_ms)?;

        Ok(DashboardSummary {
            total_ms,
            active_ms,
            idle_ms,
            prev_total_ms,
            top_apps,
            top_categories,
        })
    }

    /// Clipped totals of **all** recorded time in `[start, end)` split by
    /// `is_idle`: `(total, active, idle)`, with `active + idle == total`
    /// holding exactly. The column has no DEFAULT in the original schema,
    /// so a hand-edited database could carry a NULL flag: the `CASE` arms
    /// test `COALESCE(is_idle, FALSE)`, which counts such rows as active,
    /// so the partition survives any value the column can hold.
    fn time_split(
        &self,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> Result<(i64, i64, i64), Box<dyn std::error::Error>> {
        if start_time_ms >= end_time_ms {
            return Ok((0, 0, 0));
        }

        // Same LEAST/GREATEST clipping and half-open window as
        // `get_grouped_entry`; one pass yields all three totals.
        let sql = "SELECT \
            COALESCE(SUM(LEAST(epoch_ms(end_time), ?) - GREATEST(epoch_ms(start_time), ?)), 0), \
            COALESCE(SUM(CASE WHEN NOT COALESCE(is_idle, FALSE) \
                THEN LEAST(epoch_ms(end_time), ?) - GREATEST(epoch_ms(start_time), ?) \
                ELSE 0 END), 0), \
            COALESCE(SUM(CASE WHEN COALESCE(is_idle, FALSE) \
                THEN LEAST(epoch_ms(end_time), ?) - GREATEST(epoch_ms(start_time), ?) \
                ELSE 0 END), 0) \
            FROM activityRecords \
            WHERE epoch_ms(start_time) < ? AND epoch_ms(end_time) > ?";
        let mut stmt = self.conn.prepare(sql)?;
        let (total, active, idle) = stmt.query_row(
            params![
                end_time_ms,
                start_time_ms,
                end_time_ms,
                start_time_ms,
                end_time_ms,
                start_time_ms,
                end_time_ms,
                start_time_ms
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok((total, active, idle))
    }

    /// Activity rows of `[start, end)` grouped by category name (roadmap
    /// item 23): the tracked-time predicate of
    /// [`Self::get_grouped_entry`], LEFT JOINed to `categories` so rows
    /// without a category surface under "Uncategorized" instead of
    /// disappearing. Clipped to the range like every other aggregation.
    fn category_breakdown(
        &self,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> Result<Vec<GroupedEntry>, Box<dyn std::error::Error>> {
        if start_time_ms >= end_time_ms {
            return Ok(Vec::new());
        }

        let sql = "SELECT COALESCE(c.name, 'Uncategorized') AS name, \
            SUM(LEAST(epoch_ms(r.end_time), ?) - GREATEST(epoch_ms(r.start_time), ?)) AS total_ms \
            FROM activityRecords r \
            LEFT JOIN categories c ON r.category_id = c.id \
            WHERE epoch_ms(r.start_time) < ? AND epoch_ms(r.end_time) > ? \
                AND (r.is_idle = 0 OR r.is_audio_playing = 1) \
            GROUP BY COALESCE(c.name, 'Uncategorized') \
            ORDER BY total_ms DESC";
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(params![
            end_time_ms,
            start_time_ms,
            end_time_ms,
            start_time_ms
        ])?;

        let mut entries = Vec::new();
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

    /// Loads the persisted application settings.
    ///
    /// A database that never saved settings (no row) gets
    /// [`Settings::default`]. A corrupt document is an **error**, not a
    /// silent fallback to defaults — quietly discarding the user's settings
    /// is worse than surfacing the problem (the collector logs it and skips
    /// the tick; the UI shows it).
    pub fn get_settings(&self) -> std::result::Result<Settings, Box<dyn std::error::Error>> {
        let stored = self.conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?",
            params![SETTINGS_KEY],
            |row| row.get::<_, String>(0),
        );
        let value = match stored {
            Ok(value) => value,
            Err(duckdb::Error::QueryReturnedNoRows) => return Ok(Settings::default()),
            Err(e) => return Err(Box::new(e)),
        };
        Ok(serde_json::from_str(&value)?)
    }

    /// Persists the settings as a single JSON document under
    /// [`SETTINGS_KEY`], using the same update-then-insert upsert as
    /// [`Database::upsert_icon_entry`].
    pub fn set_settings(
        &self,
        settings: &Settings,
    ) -> std::result::Result<(), Box<dyn std::error::Error>> {
        let value = serde_json::to_string(settings)?;

        let rows = self.conn.execute(
            "UPDATE app_settings SET value = ? WHERE key = ?",
            params![value, SETTINGS_KEY],
        )?;

        if rows == 0 {
            self.conn.execute(
                "INSERT INTO app_settings(key, value) VALUES (?, ?)",
                params![SETTINGS_KEY, value],
            )?;
        }

        Ok(())
    }
}

/// The earliest session end still kept for a data retention period
/// (roadmap item 13). `retention_days` of `0` disables purging entirely —
/// the default, so a settings document saved by an older version falls
/// back to keeping everything with no migration. Pure, so the boundary is
/// unit-tested without a database or a clock.
pub(crate) fn retention_cutoff(now: DateTime<Utc>, retention_days: u32) -> Option<DateTime<Utc>> {
    if retention_days == 0 {
        return None;
    }
    // `checked_sub_signed`, not `-`: `u32::MAX` days is ~11.7 million years,
    // which predates chrono's date range and would panic the subtraction.
    // A panic here would poison the database lock, and `set_settings` runs
    // while holding it. No cutoff means nothing is old enough to purge —
    // the same behaviour as a disabled retention, which is exactly what a
    // retention period that long intends.
    now.checked_sub_signed(chrono::Duration::days(i64::from(retention_days)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, TimeZone, Utc};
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

    /// Roadmap item 36, storage acceptance: the current-activity read
    /// joins the newest recorded row with its category, so the focus
    /// page can warn about distracting apps without a second round-trip.
    #[test]
    fn current_activity_joins_the_latest_row_with_its_category() {
        let (_dir, db) = test_db();
        assert!(db.get_current_activity().unwrap().is_none());

        let social = db
            .create_category("Social", "#e0245e", "distracting")
            .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Twitter",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.create_categorization_rule(1, "twitter", "", "", social.id)
            .unwrap();
        assert_eq!(db.backfill_categorization().unwrap(), 1);

        let current = db.get_current_activity().unwrap().unwrap();
        assert_eq!(current.app_name, "Twitter");
        assert!(!current.is_idle);
        assert_eq!(current.category_name.as_deref(), Some("Social"));
        assert_eq!(current.productivity_level.as_deref(), Some("distracting"));
    }

    #[test]
    fn current_activity_carries_no_category_for_uncategorised_rows_and_an_idle_flag() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Mystery",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            true,
        ))
        .unwrap();

        let current = db.get_current_activity().unwrap().unwrap();
        assert_eq!(current.app_name, "Mystery");
        assert!(current.is_idle);
        assert_eq!(current.category_name, None);
        assert_eq!(current.productivity_level, None);
    }

    #[test]
    fn current_activity_skips_manual_rows() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        // A manual row that starts later must not become "what is open".
        db.insert_manual_entry(
            ts("2026-01-01T11:00:00Z"),
            ts("2026-01-01T11:30:00Z"),
            "typed by hand",
            "Notepad",
        )
        .unwrap();

        let current = db.get_current_activity().unwrap().unwrap();
        assert_eq!(current.app_name, "Code");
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

    /// Roadmap item 20, storage acceptance: manual rows are flagged, the
    /// collector-facing read (`get_latest_entry`) skips them, and the
    /// collector-facing write (`update_latest_entry`) never touches one —
    /// not even when the manual row is the newest row in the table. The
    /// flag survives a re-open.
    #[test]
    fn manual_entries_are_flagged_and_skipped_by_the_collector_reads() {
        let (dir, db) = test_db();

        // A collector row, then a manual row that starts much later.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        let manual_id = db
            .insert_manual_entry(
                ts("2026-01-01T14:00:00Z"),
                ts("2026-01-01T14:30:00Z"),
                "Wrote the changelog",
                "Code",
            )
            .unwrap();
        let collector_id = db.all_entry_ids().unwrap()[0];

        // The flags straight from SQL: the recorded row is not manual,
        // the hand-made one is.
        let manual_flag: bool = db
            .conn
            .query_row(
                "SELECT manual FROM activityRecords WHERE id = ?1",
                params![manual_id],
                |row| row.get(0),
            )
            .unwrap();
        let collector_flag: bool = db
            .conn
            .query_row(
                "SELECT manual FROM activityRecords WHERE id = ?1",
                params![collector_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(manual_flag, "the manual row must be flagged");
        assert!(!collector_flag, "a collector row must never be flagged");

        // The read skips the manual row even though it starts last.
        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "Code");
        assert_eq!(latest.start_time, ts("2026-01-01T10:00:00Z"));

        // The write never extends the manual row — not even when it is
        // the newest row overall (unguarded, MAX(start_time) would pick
        // the manual row and drag its end time to 15:00).
        let updated = entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T15:00:00Z",
            false,
        );
        let rows = db.update_latest_entry(&updated).unwrap();
        assert_eq!(rows, 1, "the collector row must be the one extended");
        let manual_end: String = db
            .conn
            .query_row(
                "SELECT end_time FROM activityRecords WHERE id = ?1",
                params![manual_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            manual_end, "2026-01-01 14:30:00",
            "the manual row's end time must not move"
        );

        // The outer guard's unique edge: a manual row whose start_time
        // exactly ties the newest recorded row. Unguarded,
        // `start_time = MAX(start_time)` would match both rows and
        // clobber the manual one; the guarded subquery still picks the
        // recorded row, and the outer filter keeps the tie out.
        let tied_id = db
            .insert_manual_entry(
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T10:20:00Z"),
                "Tied to the recorded row",
                "Code",
            )
            .unwrap();
        let tied_update = entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T16:00:00Z",
            false,
        );
        let rows = db.update_latest_entry(&tied_update).unwrap();
        assert_eq!(rows, 1, "only the recorded row may match the tied start");
        let tied_end: String = db
            .conn
            .query_row(
                "SELECT end_time FROM activityRecords WHERE id = ?1",
                params![tied_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            tied_end, "2026-01-01 10:20:00",
            "the tied manual row must not move"
        );

        // With only a manual row left, the extend matches nothing (the
        // guarded subquery returns NULL) instead of rewriting typed time.
        db.delete_all_entries().unwrap();
        db.insert_manual_entry(
            ts("2026-01-01T14:00:00Z"),
            ts("2026-01-01T14:30:00Z"),
            "Only manual",
            "Notes",
        )
        .unwrap();
        let rows = db.update_latest_entry(&updated).unwrap();
        assert_eq!(rows, 0, "a manual-only table must never be extended");
        assert!(db.get_latest_entry().unwrap().is_none());

        // The flag survives a re-open.
        drop(db);
        let db = Database::open(&dir.path().join("test.duckdb")).unwrap();
        assert!(db.get_latest_entry().unwrap().is_none());
        let manual_flag: bool = db
            .conn
            .query_row(
                "SELECT manual FROM activityRecords WHERE app_name = 'Notes'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(manual_flag, "the manual flag must survive a re-open");
    }

    /// Roadmap item 20, editing acceptance: an edit persists across a
    /// re-open, and the row's links and manual flag survive it. A
    /// zero-length range stays legal (the collector inserts those too).
    #[test]
    fn update_entry_persists_edits_and_keeps_links_and_flag() {
        let (dir, db) = test_db();
        let project = db.create_project("Changelog").unwrap();
        let tag = db.create_tag("docs").unwrap();
        let id = db
            .insert_manual_entry(
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T10:20:00Z"),
                "old title",
                "Code",
            )
            .unwrap();
        db.set_entry_projects(id, &[project.id]).unwrap();
        db.set_entry_tags(id, &[tag.id]).unwrap();

        let rows = db
            .update_entry(
                id,
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T11:00:00Z"),
                "new title",
                "Code",
            )
            .unwrap();
        assert_eq!(rows, 1);

        // Zero-length stays legal.
        let rows = db
            .update_entry(
                id,
                ts("2026-01-02T09:00:00Z"),
                ts("2026-01-02T09:00:00Z"),
                "zero length",
                "Code",
            )
            .unwrap();
        assert_eq!(rows, 1);

        // The edit survives a re-open, and the links and flag survived
        // the edit untouched.
        drop(db);
        let db = Database::open(&dir.path().join("test.duckdb")).unwrap();
        let all = db.all_entries().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].start_time, ts("2026-01-02T09:00:00Z"));
        assert_eq!(all[0].end_time, ts("2026-01-02T09:00:00Z"));
        assert_eq!(all[0].title, "zero length");
        assert_eq!(db.list_entry_projects(id).unwrap(), vec![project]);
        assert_eq!(db.list_entry_tags(id).unwrap(), vec![tag]);
        let manual_flag: bool = db
            .conn
            .query_row(
                "SELECT manual FROM activityRecords WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(manual_flag, "editing must not clear the manual flag");
        let category: Option<i64> = db
            .conn
            .query_row(
                "SELECT category_id FROM activityRecords WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(category, None, "no rule exists, so no category was set");
    }

    /// Roadmap item 20, validation: an inverted range is rejected with a
    /// friendly error **before any write** — on both the insert and the
    /// update path — a start time already held by another live row is
    /// rejected too, and editing requires an existing id (a missing one
    /// fails loudly, never as a silent no-op).
    #[test]
    fn entry_edits_validate_the_range_and_require_an_existing_id() {
        let (_dir, db) = test_db();

        // Inverted range on the manual insert: friendly error, nothing
        // written — and the connection stays usable, which the insert
        // right after it proves.
        let inverted = db
            .insert_manual_entry(
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T09:00:00Z"),
                "inverted",
                "Code",
            )
            .unwrap_err();
        assert!(
            inverted.to_string().contains("must not be before"),
            "unexpected error: {inverted}"
        );

        let id = db
            .insert_manual_entry(
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T10:20:00Z"),
                "valid",
                "Code",
            )
            .unwrap();

        // Inverted range on the update: same discipline, and the row is
        // untouched.
        let inverted = db
            .update_entry(
                id,
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T09:00:00Z"),
                "inverted",
                "Code",
            )
            .unwrap_err();
        assert!(
            inverted.to_string().contains("must not be before"),
            "unexpected error: {inverted}"
        );
        assert_eq!(db.all_entries().unwrap()[0].title, "valid");

        // Tie guard: a start time already held by another live row is
        // rejected before any write — the collector keys on start_time
        // with no tie-break, so a tie would let an extend clobber two
        // rows.
        db.insert_manual_entry(
            ts("2026-01-02T09:00:00Z"),
            ts("2026-01-02T09:30:00Z"),
            "other",
            "Code",
        )
        .unwrap();
        let tie = db
            .update_entry(
                id,
                ts("2026-01-02T09:00:00Z"),
                ts("2026-01-02T09:05:00Z"),
                "tie",
                "Code",
            )
            .unwrap_err();
        assert!(
            tie.to_string().contains("already starts"),
            "unexpected error: {tie}"
        );
        assert_eq!(db.all_entries().unwrap().len(), 2, "nothing was written");

        // Missing id: the error the command layer maps to
        // "Entry {id} does not exist" — not silently no-op.
        let is_no_rows = |e: Box<dyn std::error::Error>| {
            e.downcast_ref::<duckdb::Error>()
                .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows))
        };
        assert!(is_no_rows(
            db.update_entry(
                9999,
                ts("2026-01-01T10:00:00Z"),
                ts("2026-01-01T10:00:00Z"),
                "ghost",
                "Code",
            )
            .unwrap_err()
        ));
        assert_eq!(db.all_entries().unwrap().len(), 2, "nothing was written");
    }

    /// Roadmap item 14 acceptance: for a fixed dataset in a temp DB, the
    /// exported content matches the DB rows exactly.
    #[test]
    fn exported_content_matches_db_rows_for_a_fixed_dataset() {
        use crate::core::export::{entries_to_csv, entries_to_json};

        let (_dir, db) = test_db();
        // Inserted out of chronological order on purpose: the export must
        // come back sorted by start_time.
        db.insert_activity_entry(&entry(
            "Span",
            "2026-01-05T10:00:00Z",
            "2026-01-05T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Zoom",
            "2026-01-05T09:00:00Z",
            "2026-01-05T09:45:00Z",
            true,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Slack",
            "2026-01-06T08:15:00Z",
            "2026-01-06T08:20:00Z",
            false,
        ))
        .unwrap();

        let rows = db.all_entries().unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows.iter().map(|e| e.app_name.as_str()).collect::<Vec<_>>(),
            vec!["Zoom", "Span", "Slack"],
            "all_entries must be ordered by start_time"
        );

        // The exact CSV bytes the database contains, header first.
        assert_eq!(
            entries_to_csv(&rows),
            "startTime,endTime,title,processPath,appName,isIdle,isAudioPlaying\n\
             2026-01-05T09:00:00.000Z,2026-01-05T09:45:00.000Z,Zoom title,C:\\Program Files\\Zoom\\Zoom.exe,Zoom,true,false\n\
             2026-01-05T10:00:00.000Z,2026-01-05T10:30:00.000Z,Span title,C:\\Program Files\\Span\\Span.exe,Span,false,false\n\
             2026-01-06T08:15:00.000Z,2026-01-06T08:20:00.000Z,Slack title,C:\\Program Files\\Slack\\Slack.exe,Slack,false,false\n"
        );

        // The JSON agrees with both the database rows and the CSV: same
        // order, same values, same timestamps.
        let parsed: Vec<serde_json::Value> = serde_json::from_str(&entries_to_json(&rows)).unwrap();
        assert_eq!(parsed.len(), rows.len(), "JSON must carry every row");
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(parsed[i]["appName"], serde_json::json!(row.app_name));
            assert_eq!(parsed[i]["title"], serde_json::json!(row.title));
            assert_eq!(
                parsed[i]["processPath"],
                serde_json::json!(row.process_path.to_string_lossy())
            );
            assert_eq!(
                parsed[i]["startTime"],
                serde_json::json!(row
                    .start_time
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            );
            assert_eq!(
                parsed[i]["endTime"],
                serde_json::json!(row
                    .end_time
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
            );
            assert_eq!(parsed[i]["isIdle"], serde_json::json!(row.is_idle));
            assert_eq!(
                parsed[i]["isAudioPlaying"],
                serde_json::json!(row.is_audio_playing)
            );
        }
    }

    /// Roadmap item 15: backup produces a copy that reopens with data
    /// intact — including a change written after the last insert, which
    /// requires the WAL to be flushed into the main file before the copy
    /// (the explicit `CHECKPOINT`, plus the clean-shutdown checkpoint that
    /// dropping the parked connection performs).
    #[test]
    fn backup_produces_a_copy_that_reopens_with_data_intact() {
        let dir = TempDir::new().unwrap();
        let live = dir.path().join("live.duckdb");
        let backup = dir.path().join("backup.duckdb");

        {
            let mut db = Database::open(&live).unwrap();
            db.insert_entries(&[
                entry(
                    "Span",
                    "2026-01-05T10:00:00Z",
                    "2026-01-05T10:30:00Z",
                    false,
                ),
                entry("Zoom", "2026-01-05T09:00:00Z", "2026-01-05T09:45:00Z", true),
            ])
            .unwrap();
            // Extend the newest entry after the inserts: a backup that only
            // copied a stale main file would silently lose this change.
            db.update_latest_entry(&entry(
                "Span",
                "2026-01-05T10:00:00Z",
                "2026-01-05T11:00:00Z",
                false,
            ))
            .unwrap();
            db.backup_to(&backup).unwrap();
        }

        let reopened = Database::open(&backup).unwrap();
        let rows = reopened.all_entries().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].app_name, "Zoom");
        assert_eq!(rows[1].app_name, "Span");
        assert_eq!(rows[1].end_time, ts("2026-01-05T11:00:00Z"));
        assert_eq!(rows[1].title, "Span title");
        assert!(rows[0].is_idle);
    }

    /// Roadmap item 15: restore replaces the live DB with the backup's
    /// contents (temp paths only — the real database is never touched), a
    /// failed restore leaves the live DB intact.
    #[test]
    fn restore_from_replaces_the_live_database() {
        let dir = TempDir::new().unwrap();
        let live = dir.path().join("live.duckdb");
        let backup = dir.path().join("backup.duckdb");

        // The "golden" state that a later restore must bring back.
        let golden = entry(
            "Golden",
            "2026-02-01T08:00:00Z",
            "2026-02-01T08:10:00Z",
            false,
        );
        {
            let mut db = Database::open(&live).unwrap();
            db.insert_entries(&[golden]).unwrap();
            db.backup_to(&backup).unwrap();
        }

        // The live DB drifts away from the backup (delete everything, add
        // new rows), then restore replaces it with the backup's contents.
        // `db` is scoped because DuckDB refuses a second open of the same
        // file within one process — the fresh open below must happen after
        // this connection is closed, exactly like the app (which holds a
        // single `Database` in its managed state).
        {
            let mut db = Database::open(&live).unwrap();
            db.insert_entries(&[entry(
                "Drift",
                "2026-02-02T08:00:00Z",
                "2026-02-02T08:10:00Z",
                false,
            )])
            .unwrap();
            db.delete_all_entries().unwrap();
            assert_eq!(db.all_entries().unwrap().len(), 0);

            db.restore_from(&backup).unwrap();

            let rows = db.all_entries().unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].app_name, "Golden");
            assert_eq!(rows[0].start_time, ts("2026-02-01T08:00:00Z"));
            rows
        };

        // The replacement is visible to a fresh open of the same file too.
        let reopened = Database::open(&live).unwrap();
        assert_eq!(reopened.all_entries().unwrap().len(), 1);
        drop(reopened);

        // A failed restore (missing backup file) errors out and leaves the
        // live database untouched — the connection was never parked.
        let mut db = Database::open(&live).unwrap();
        let missing = dir.path().join("missing.duckdb");
        assert!(db.restore_from(&missing).is_err());
        assert_eq!(
            db.all_entries().unwrap().len(),
            1,
            "live DB must survive a failed restore"
        );
    }

    /// Review fix (item 15): `backup_to` refuses to copy the live database
    /// onto itself — `std::fs::copy` has no same-file guard, and the copy
    /// would truncate the only copy that exists. The guard canonicalizes
    /// both paths, so a differently spelled path to the same file is
    /// caught too.
    #[test]
    fn backup_to_refuses_the_live_database_path() {
        let dir = TempDir::new().unwrap();
        let live = dir.path().join("live.duckdb");
        let mut db = Database::open(&live).unwrap();
        db.insert_entries(&[entry(
            "Golden",
            "2026-02-01T08:00:00Z",
            "2026-02-01T08:10:00Z",
            false,
        )])
        .unwrap();

        // The exact same path…
        assert!(db.backup_to(&live).is_err());
        // …and the same file spelled differently (an extra `.` component),
        // which the guard must normalize before comparing.
        let spelled_differently = dir.path().join(".").join("live.duckdb");
        assert!(db.backup_to(&spelled_differently).is_err());

        assert_eq!(
            db.all_entries().unwrap().len(),
            1,
            "live DB must survive a refused same-file backup"
        );
    }

    /// Review fix (item 15): the probe must reject a valid DuckDB file that
    /// is *not* a backup of this app — otherwise restoring from, say,
    /// another tool's database would silently wipe the live DB with a
    /// foreign file. The rejected file must also be left untouched: the
    /// probe does not migrate it.
    #[test]
    fn restore_from_refuses_a_foreign_database_file() {
        let dir = TempDir::new().unwrap();
        let live = dir.path().join("live.duckdb");
        let foreign = dir.path().join("foreign.duckdb");

        {
            let db = Database::open(&live).unwrap();
            db.insert_entries(&[entry(
                "Golden",
                "2026-02-01T08:00:00Z",
                "2026-02-01T08:10:00Z",
                false,
            )])
            .unwrap();
        }

        // A valid DuckDB database without `activityRecords`.
        {
            let conn = Connection::open(&foreign).unwrap();
            conn.execute_batch("CREATE TABLE unrelated (x INTEGER)")
                .unwrap();
        }

        let mut db = Database::open(&live).unwrap();
        // `ActivityEntry` has no Debug, so `unwrap_err` is unavailable.
        let err = db.restore_from(&foreign).err().unwrap();
        assert!(
            err.to_string().contains("not a database backup"),
            "the error must explain why the file was rejected: {err}"
        );
        // The live DB is untouched, and no temporary debris was left.
        assert_eq!(
            db.all_entries().unwrap().len(),
            1,
            "live DB must survive a refused foreign restore"
        );
        assert!(!dir.path().join("live.duckdb.tmp").exists());

        // The probe did not write to the foreign file: it still has only
        // its own table, none of the app's schema.
        let probe_again = Connection::open(&foreign).unwrap();
        let app_tables: i64 = probe_again
            .query_row(
                "SELECT COUNT(*) FROM information_schema.tables \
                 WHERE table_name IN ('activityRecords', 'schema_meta')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(app_tables, 0, "a rejected file must not be migrated");
        drop(probe_again);
    }

    /// Roadmap item 15: JSON import recreates rows 1:1 (fixed dataset,
    /// temp DBs only). Importing the same document twice appends the rows
    /// again — documented, non-transactional behavior.
    #[test]
    fn json_import_recreates_rows_one_to_one() {
        use crate::core::export::{entries_from_json, entries_to_json};

        let dir = TempDir::new().unwrap();
        let source = dir.path().join("source.duckdb");
        let target = dir.path().join("target.duckdb");

        // Deliberately out of chronological order; the export must sort.
        let rows = [
            entry(
                "Span",
                "2026-01-05T10:00:00Z",
                "2026-01-05T10:30:00Z",
                false,
            ),
            entry("Zoom", "2026-01-05T09:00:00Z", "2026-01-05T09:45:00Z", true),
            entry(
                "Slack",
                "2026-01-06T08:15:00Z",
                "2026-01-06T08:20:00Z",
                false,
            ),
        ];
        let source_db = Database::open(&source).unwrap();
        source_db.insert_entries(&rows).unwrap();

        // Export to a file, read it back from disk, import into a fresh DB.
        let export_path = dir.path().join("export.json");
        std::fs::write(
            &export_path,
            entries_to_json(&source_db.all_entries().unwrap()),
        )
        .unwrap();
        let parsed = entries_from_json(&std::fs::read_to_string(&export_path).unwrap()).unwrap();
        let target_db = Database::open(&target).unwrap();
        assert_eq!(target_db.insert_entries(&parsed).unwrap(), 3);

        // 1:1: every row, every field, same order (fixtures use whole
        // seconds, so the millisecond timestamps round-trip exactly).
        let imported = target_db.all_entries().unwrap();
        assert_eq!(imported.len(), 3);
        let apps: Vec<&str> = imported.iter().map(|e| e.app_name.as_str()).collect();
        assert_eq!(apps, vec!["Zoom", "Span", "Slack"]);
        for (got, app) in imported.iter().zip(["Zoom", "Span", "Slack"]) {
            let want = rows.iter().find(|r| r.app_name == app).unwrap();
            assert_eq!(got.start_time, want.start_time);
            assert_eq!(got.end_time, want.end_time);
            assert_eq!(got.title, want.title);
            assert_eq!(got.process_path, want.process_path);
            assert_eq!(got.is_idle, want.is_idle);
            assert_eq!(got.is_audio_playing, want.is_audio_playing);
        }

        // A second import of the same document appends the rows again.
        assert_eq!(target_db.insert_entries(&parsed).unwrap(), 3);
        assert_eq!(target_db.all_entries().unwrap().len(), 6);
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

    /// All app names currently stored, in ascending start-time order.
    fn stored_apps(db: &Database) -> Vec<String> {
        let mut stmt = db
            .conn
            .prepare("SELECT app_name FROM activityRecords ORDER BY start_time")
            .unwrap();
        stmt.query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect()
    }

    fn epoch_ms(s: &str) -> i64 {
        ts(s).timestamp_millis()
    }

    /// Roadmap item 12, "everything" mode: the delete removes every row,
    /// reports the count, and is a harmless no-op on an empty table.
    #[test]
    fn delete_all_entries_removes_every_row() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            true,
        ))
        .unwrap();

        assert_eq!(db.delete_all_entries().unwrap(), 2);
        assert!(stored_apps(&db).is_empty());
        assert!(db.get_latest_entry().unwrap().is_none());

        // Deleting an already-empty table is a no-op, not an error.
        assert_eq!(db.delete_all_entries().unwrap(), 0);
    }

    /// Roadmap item 12, date-range mode: exactly the rows whose session
    /// *starts* inside `[start, end)` are removed — the range start is
    /// inclusive, the end exclusive, and a session that began before the
    /// range (but continues into it) survives. Empty/inverted ranges
    /// delete nothing.
    #[test]
    fn delete_entries_between_removes_exactly_the_rows_starting_in_the_range() {
        let (_dir, db) = test_db();
        // Starts before the range, continues into it: kept.
        db.insert_activity_entry(&entry(
            "Spanning",
            "2026-01-04T23:00:00Z",
            "2026-01-06T01:00:00Z",
            false,
        ))
        .unwrap();
        // One second before the range starts: kept.
        db.insert_activity_entry(&entry(
            "Before",
            "2026-01-05T09:59:59Z",
            "2026-01-05T10:00:00Z",
            false,
        ))
        .unwrap();
        // Exactly at the range start: deleted (inclusive).
        db.insert_activity_entry(&entry(
            "AtStart",
            "2026-01-05T10:00:00Z",
            "2026-01-05T10:05:00Z",
            false,
        ))
        .unwrap();
        // Just before the range end: deleted.
        db.insert_activity_entry(&entry(
            "NearEnd",
            "2026-01-05T10:59:59Z",
            "2026-01-05T11:00:00Z",
            false,
        ))
        .unwrap();
        // Exactly at the range end: kept (exclusive).
        db.insert_activity_entry(&entry(
            "AtEnd",
            "2026-01-05T11:00:00Z",
            "2026-01-05T11:05:00Z",
            false,
        ))
        .unwrap();

        let start = epoch_ms("2026-01-05T10:00:00Z");
        let end = epoch_ms("2026-01-05T11:00:00Z");
        assert_eq!(db.delete_entries_between(start, end).unwrap(), 2);
        assert_eq!(stored_apps(&db), vec!["Spanning", "Before", "AtEnd"]);

        // An empty or inverted range deletes nothing.
        assert_eq!(db.delete_entries_between(start, start).unwrap(), 0);
        assert_eq!(db.delete_entries_between(end, start).unwrap(), 0);
        assert_eq!(stored_apps(&db).len(), 3);
    }

    /// Roadmap item 12, per-app mode: exactly the rows of one app are
    /// removed, other apps are untouched, and an empty app name is a
    /// guard that never becomes an accidental wipe.
    #[test]
    fn delete_entries_for_app_removes_exactly_that_app() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:05:00Z",
            false,
        ))
        .unwrap();

        assert_eq!(db.delete_entries_for_app("Code").unwrap(), 2);
        assert_eq!(stored_apps(&db), vec!["Firefox"]);

        // An unknown app deletes nothing.
        assert_eq!(db.delete_entries_for_app("Spotify").unwrap(), 0);

        // An empty or blank app name never becomes an accidental wipe.
        assert_eq!(db.delete_entries_for_app("").unwrap(), 0);
        assert_eq!(db.delete_entries_for_app("   ").unwrap(), 0);
        // Surrounding whitespace is trimmed before matching (exact, but
        // case-sensitive — "firefox" would match nothing).
        assert_eq!(db.delete_entries_for_app(" Firefox ").unwrap(), 1);
        assert!(stored_apps(&db).is_empty());
    }

    #[test]
    fn retention_cutoff_is_none_when_disabled_and_shifts_by_days() {
        let now = ts("2026-01-15T12:00:00Z");
        // 0 days means "keep forever": no purge should run at all.
        assert_eq!(retention_cutoff(now, 0), None);
        // Otherwise the cutoff is exactly `retention_days` before `now`.
        assert_eq!(retention_cutoff(now, 1), Some(ts("2026-01-14T12:00:00Z")));
        assert_eq!(retention_cutoff(now, 10), Some(ts("2026-01-05T12:00:00Z")));
        // An enormous period (u32::MAX days ≈ 11.7 million years) would
        // overflow the subtraction — it must degrade to "nothing is old
        // enough to purge", never panic.
        assert_eq!(retention_cutoff(now, u32::MAX), None);
    }

    #[test]
    fn purge_if_retention_configured_purges_only_when_enabled() {
        let (_dir, db) = test_db();
        // Old: predates every plausible cutoff, even a 1-day retention.
        db.insert_activity_entry(&entry(
            "OldApp",
            "1999-12-31T23:00:00Z",
            "2000-01-01T00:00:00Z",
            false,
        ))
        .unwrap();
        // Fresh: always within a 1-day retention, whatever day the test
        // runs on (its end is one hour before the clock).
        let fresh_end = (Utc::now() - chrono::Duration::hours(1)).to_rfc3339();
        let fresh_start = (Utc::now() - chrono::Duration::hours(2)).to_rfc3339();
        db.insert_activity_entry(&entry("NewApp", &fresh_start, &fresh_end, false))
            .unwrap();

        // Disabled (0): nothing is purged, no matter how old the data is.
        db.purge_if_retention_configured(&Settings {
            retention_days: 0,
            ..Default::default()
        });
        assert_eq!(stored_apps(&db), vec!["OldApp", "NewApp"]);

        // Enabled (1 day): only the old row is purged, the fresh one stays.
        db.purge_if_retention_configured(&Settings {
            retention_days: 1,
            ..Default::default()
        });
        assert_eq!(stored_apps(&db), vec!["NewApp"]);
    }

    #[test]
    fn purge_removes_rows_ended_before_the_cutoff_and_keeps_newer_ones() {
        let (_dir, db) = test_db();
        // Old: ended before the cutoff.
        db.insert_activity_entry(&entry(
            "OldApp",
            "2026-01-01T09:00:00Z",
            "2026-01-01T10:00:00Z",
            false,
        ))
        .unwrap();
        // Spanning: started before the cutoff but ended after it — kept,
        // because the anchor is the session end, not its start.
        db.insert_activity_entry(&entry(
            "SpanApp",
            "2025-12-01T09:00:00Z",
            "2026-01-10T10:00:00Z",
            false,
        ))
        .unwrap();
        // Boundary: ended exactly at the cutoff — the comparison is strict
        // `<`, so this row is kept.
        db.insert_activity_entry(&entry(
            "EdgeApp",
            "2026-01-04T23:00:00Z",
            "2026-01-05T00:00:00Z",
            false,
        ))
        .unwrap();
        // Recent: ended after the cutoff.
        db.insert_activity_entry(&entry(
            "NewApp",
            "2026-01-10T11:00:00Z",
            "2026-01-10T12:00:00Z",
            false,
        ))
        .unwrap();
        // Still open (its end is extended into the future) — must never be
        // purged while the session lives.
        db.insert_activity_entry(&entry(
            "LiveApp",
            "2026-01-14T09:00:00Z",
            "2026-12-31T00:00:00Z",
            false,
        ))
        .unwrap();

        let cutoff = ts("2026-01-05T00:00:00Z");
        assert_eq!(db.purge_entries_older_than(cutoff).unwrap(), 1);
        assert_eq!(
            stored_apps(&db),
            vec!["SpanApp", "EdgeApp", "NewApp", "LiveApp"],
            "only the row ended strictly before the cutoff may be removed"
        );

        // Purging again at the same cutoff is a no-op.
        assert_eq!(db.purge_entries_older_than(cutoff).unwrap(), 0);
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

    /// Local midnight (epoch ms) of `y-m-d` in a fixed-offset zone, so tests
    /// exercise the same calendar arithmetic the frontend does without relying
    /// on the machine's real time zone.
    fn local_midnight_ms(y: i32, m: u32, d: u32, offset_secs: i32) -> i64 {
        chrono::FixedOffset::east_opt(offset_secs)
            .unwrap()
            .with_ymd_and_hms(y, m, d, 0, 0, 0)
            .unwrap()
            .timestamp_millis()
    }

    /// A session crossing local midnight is split: the part before midnight
    /// counts toward day 1, the part after counts toward day 2, and neither
    /// day sees the other's time.
    #[test]
    fn grouped_entry_splits_sessions_across_local_midnight() {
        let (_dir, db) = test_db();
        // A fixed-offset zone 2h ahead of UTC. A session running from
        // 22:00 local day 1 to 02:00 local day 2 crosses local midnight.
        let off = 2 * 3600;
        let day1 = local_midnight_ms(2026, 1, 10, off);
        let day2 = local_midnight_ms(2026, 1, 11, off);
        let day3 = local_midnight_ms(2026, 1, 12, off);

        // 2026-01-10 22:00 local -> 2026-01-11 02:00 local (= 20:00Z -> 00:00Z next day)
        db.insert_activity_entry(&ActivityEntry {
            start_time: chrono::FixedOffset::east_opt(off)
                .unwrap()
                .with_ymd_and_hms(2026, 1, 10, 22, 0, 0)
                .unwrap()
                .with_timezone(&Utc),
            end_time: chrono::FixedOffset::east_opt(off)
                .unwrap()
                .with_ymd_and_hms(2026, 1, 11, 2, 0, 0)
                .unwrap()
                .with_timezone(&Utc),
            title: "Crossing".to_string(),
            process_path: PathBuf::from("C:\\Program Files\\Cross\\cross.exe"),
            app_name: "Cross".to_string(),
            is_idle: false,
            is_audio_playing: false,
        })
        .unwrap();

        // Day 1 window [day1, day2): only 22:00->24:00 local = 2h.
        let day1_rows = db.get_grouped_entry("app_name", day1, day2).unwrap();
        assert_eq!(day1_rows.len(), 1);
        assert_eq!(day1_rows[0].name, "Cross");
        assert_eq!(day1_rows[0].total_ms, 2 * 3600 * 1000);

        // Day 2 window [day2, day3): only 00:00->02:00 local = 2h.
        let day2_rows = db.get_grouped_entry("app_name", day2, day3).unwrap();
        assert_eq!(day2_rows.len(), 1);
        assert_eq!(day2_rows[0].total_ms, 2 * 3600 * 1000);

        // A full-day query spanning both returns the whole 4h, deduplicated.
        let both = db.get_grouped_entry("app_name", day1, day3).unwrap();
        assert_eq!(both[0].total_ms, 4 * 3600 * 1000);
    }

    /// The query window is half-open and clips sessions to its edges: a
    /// session ending exactly at the start is excluded, one starting exactly
    /// at the end is excluded, and a session overlapping is clipped, not
    /// counted whole.
    #[test]
    fn grouped_entry_clips_to_half_open_window() {
        let (_dir, db) = test_db();
        let start = ts("2026-01-10T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-11T00:00:00Z").timestamp_millis();

        // Ends exactly at the window start -> zero overlap -> excluded.
        db.insert_activity_entry(&entry(
            "Before",
            "2026-01-09T23:00:00Z",
            "2026-01-10T00:00:00Z",
            false,
        ))
        .unwrap();
        // Starts exactly at the window end -> zero overlap -> excluded.
        db.insert_activity_entry(&entry(
            "After",
            "2026-01-11T00:00:00Z",
            "2026-01-11T01:00:00Z",
            false,
        ))
        .unwrap();
        // Overlaps the window -> clipped to [start, end), not counted whole.
        db.insert_activity_entry(&entry(
            "Overlaps",
            "2026-01-09T23:00:00Z",
            "2026-01-10T02:00:00Z",
            false,
        ))
        .unwrap();

        let rows = db.get_grouped_entry("app_name", start, end).unwrap();
        assert_eq!(rows.len(), 1, "only the overlapping session is counted");
        assert_eq!(rows[0].name, "Overlaps");
        assert_eq!(rows[0].total_ms, 2 * 3600 * 1000, "clipped to the window");
    }

    /// An empty or inverted range matches nothing and never errors.
    #[test]
    fn grouped_entry_empty_or_inverted_range_is_noop() {
        let (_dir, db) = test_db();
        let start = ts("2026-01-10T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-11T00:00:00Z").timestamp_millis();
        db.insert_activity_entry(&entry(
            "App",
            "2026-01-10T05:00:00Z",
            "2026-01-10T06:00:00Z",
            false,
        ))
        .unwrap();

        // Empty range (start == end) and inverted range (start > end).
        assert!(db
            .get_grouped_entry("app_name", start, start)
            .unwrap()
            .is_empty());
        assert!(db
            .get_grouped_entry("app_name", end, start)
            .unwrap()
            .is_empty());
    }

    /// Real DST days: the aggregation windows are built from actual
    /// Europe/Paris 2025 transition instants (fall-back Oct 26 is a 25 h
    /// real-time day, spring-forward Mar 30 a 23 h one), so totals follow
    /// real elapsed time instead of assuming a fixed 24 h day.
    #[test]
    fn grouped_entry_handles_dst_length_windows() {
        let (_dir, db) = test_db();
        // Paris offsets: CEST = UTC+2 (summer), CET = UTC+1 (winter).
        let cest = 2 * 3600;
        let cet = 3600;

        // Fall-back: local midnight Oct 26 (CEST) -> local midnight Oct 27
        // (CET) spans 25 h of real time; the 03:00 CEST -> 02:00 CET
        // transition happens inside this window.
        let fall_start = local_midnight_ms(2025, 10, 26, cest);
        let fall_end = local_midnight_ms(2025, 10, 27, cet);
        assert_eq!(fall_end - fall_start, 25 * 3600 * 1000);
        db.insert_activity_entry(&entry(
            "FallSpan",
            "2025-10-25T22:00:00Z",
            "2025-10-26T23:00:00Z",
            false,
        ))
        .unwrap();
        let fall_rows = db
            .get_grouped_entry("app_name", fall_start, fall_end)
            .unwrap();
        assert_eq!(fall_rows[0].total_ms, 25 * 3600 * 1000);

        // A 24 h window on the same day clips the session to 24 h, not 25 h.
        let day_rows = db
            .get_grouped_entry("app_name", fall_start, fall_start + 24 * 3600 * 1000)
            .unwrap();
        assert_eq!(day_rows[0].total_ms, 24 * 3600 * 1000);

        // Spring-forward: local midnight Mar 30 (CET) -> local midnight Mar 31
        // (CEST) spans 23 h of real time; the 02:00 CET -> 03:00 CEST
        // transition happens inside this window.
        let spring_start = local_midnight_ms(2025, 3, 30, cet);
        let spring_end = local_midnight_ms(2025, 3, 31, cest);
        assert_eq!(spring_end - spring_start, 23 * 3600 * 1000);
        db.insert_activity_entry(&entry(
            "SpringSpan",
            "2025-03-29T23:00:00Z",
            "2025-03-30T22:00:00Z",
            false,
        ))
        .unwrap();
        let spring_rows = db
            .get_grouped_entry("app_name", spring_start, spring_end)
            .unwrap();
        assert_eq!(spring_rows[0].total_ms, 23 * 3600 * 1000);
    }

    // --- Roadmap item 23: dashboard summary ------------------------------

    #[test]
    fn dashboard_summary_splits_all_recorded_time() {
        let (_dir, db) = test_db();
        // 10 minutes active.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:10:00Z",
            false,
        ))
        .unwrap();
        // 5 minutes plain idle.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            true,
        ))
        .unwrap();
        // 3 minutes idle with audio: idle for the split, but tracked for
        // the top lists (see the next test).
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
        let summary = db.get_dashboard_summary(start, end).unwrap();

        assert_eq!(
            summary.total_ms,
            18 * 60 * 1000,
            "the total is all recorded time, idle included"
        );
        assert_eq!(summary.active_ms, 10 * 60 * 1000);
        assert_eq!(summary.idle_ms, 8 * 60 * 1000, "plain idle + audio idle");
        assert_eq!(
            summary.active_ms + summary.idle_ms,
            summary.total_ms,
            "the split is an exact partition of the total"
        );
    }

    #[test]
    fn dashboard_summary_previous_period_is_the_same_length_window_before() {
        let (_dir, db) = test_db();
        // Previous window [10:00, 12:00): 30 minutes active.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:30:00Z",
            false,
        ))
        .unwrap();
        // Current window [12:00, 14:00): 1 h active, 15 m idle.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T12:00:00Z",
            "2026-01-01T13:00:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T13:00:00Z",
            "2026-01-01T13:15:00Z",
            true,
        ))
        .unwrap();

        let start = ts("2026-01-01T12:00:00Z").timestamp_millis();
        let end = ts("2026-01-01T14:00:00Z").timestamp_millis();
        let summary = db.get_dashboard_summary(start, end).unwrap();

        assert_eq!(summary.total_ms, 75 * 60 * 1000);
        assert_eq!(
            summary.prev_total_ms,
            30 * 60 * 1000,
            "the 2 h window right before the current one"
        );
    }

    #[test]
    fn dashboard_summary_top_apps_and_categories_use_tracked_time() {
        let (_dir, db) = test_db();
        // "Focus", not "Work": the initial schema seeds a default "Work"
        // category, and names are unique.
        let focus = db
            .create_category("Focus", "#16a34a", "productive")
            .unwrap();
        // Any app containing "code" lands in Focus; inserted entries are
        // categorized through the same rule path as the collector.
        db.create_categorization_rule(1, "Code", "", "", focus.id)
            .unwrap();

        // 20 minutes of Code — categorized "Focus" at insert time.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:20:00Z",
            false,
        ))
        .unwrap();
        // 5 minutes idle Firefox: no rule, no audio — in neither top list.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            true,
        ))
        .unwrap();
        // 3 minutes idle Spotify with audio: tracked, no rule —
        // "Uncategorized".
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
        let summary = db.get_dashboard_summary(start, end).unwrap();

        let apps: Vec<(&str, i64)> = summary
            .top_apps
            .iter()
            .map(|g| (g.name.as_str(), g.total_ms))
            .collect();
        assert_eq!(
            apps,
            vec![("Code", 20 * 60 * 1000), ("Spotify", 3 * 60 * 1000)],
            "top apps follow the get_grouped_data predicate"
        );
        let categories: Vec<(&str, i64)> = summary
            .top_categories
            .iter()
            .map(|g| (g.name.as_str(), g.total_ms))
            .collect();
        assert_eq!(
            categories,
            vec![("Focus", 20 * 60 * 1000), ("Uncategorized", 3 * 60 * 1000)],
            "category-less tracked rows surface under Uncategorized"
        );
    }

    #[test]
    fn dashboard_summary_empty_or_inverted_range_is_zeroed() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:10:00Z",
            false,
        ))
        .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        for (s, e) in [(start, start), (start + 1000, start)] {
            let summary = db.get_dashboard_summary(s, e).unwrap();
            assert_eq!(summary.total_ms, 0);
            assert_eq!(summary.active_ms, 0);
            assert_eq!(summary.idle_ms, 0);
            assert_eq!(summary.prev_total_ms, 0);
            assert!(summary.top_apps.is_empty());
            assert!(summary.top_categories.is_empty());
        }
    }

    #[test]
    fn dashboard_summary_clips_sessions_across_midnight() {
        let (_dir, db) = test_db();
        // Dec 31 23:00 -> Jan 1 01:00: one hour belongs to each side of the
        // window's start, so the session is clipped on both sides.
        db.insert_activity_entry(&entry(
            "Code",
            "2025-12-31T23:00:00Z",
            "2026-01-01T01:00:00Z",
            false,
        ))
        .unwrap();

        let today_start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let today_end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let summary = db.get_dashboard_summary(today_start, today_end).unwrap();

        assert_eq!(
            summary.total_ms,
            60 * 60 * 1000,
            "only the 00:00–01:00 part falls in today's window"
        );
        assert_eq!(
            summary.prev_total_ms,
            60 * 60 * 1000,
            "the 23:00–00:00 part lands in the previous period"
        );
    }

    #[test]
    fn dashboard_summary_today_so_far_compares_the_window_before_midnight() {
        let (_dir, db) = test_db();
        // 4 h yesterday 10:00–14:00 …
        db.insert_activity_entry(&entry(
            "Code",
            "2025-12-31T10:00:00Z",
            "2025-12-31T14:00:00Z",
            false,
        ))
        .unwrap();
        // … and 2 h today 00:00–02:00.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T00:00:00Z",
            "2026-01-01T02:00:00Z",
            false,
        ))
        .unwrap();

        // Today so far: [00:00, 14:00), span 14 h → the previous period is
        // [yesterday 10:00, yesterday 24:00), *not* yesterday 00:00–14:00.
        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-01T14:00:00Z").timestamp_millis();
        let summary = db.get_dashboard_summary(start, end).unwrap();

        assert_eq!(summary.total_ms, 2 * 3_600_000);
        assert_eq!(
            summary.prev_total_ms,
            4 * 3_600_000,
            "the 14 h window right before today's midnight"
        );
    }

    #[test]
    fn dashboard_summary_partition_survives_a_null_is_idle_flag() {
        let (_dir, db) = test_db();
        // Hand-crafted row: `is_idle` has no DEFAULT in the original
        // schema, so a NULL flag is possible outside the app's write path.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:30:00',
                    'mystery', 'C:\\Program Files\\Mystery\\mystery.exe', 'Mystery', NULL, false, NULL, 1, false
                )",
                params![],
            )
            .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let summary = db.get_dashboard_summary(start, end).unwrap();

        assert_eq!(summary.total_ms, 30 * 60 * 1000);
        assert_eq!(summary.active_ms, 30 * 60 * 1000, "NULL counts as active");
        assert_eq!(summary.idle_ms, 0);
        assert_eq!(
            summary.active_ms + summary.idle_ms,
            summary.total_ms,
            "the partition is exact whatever the flag holds"
        );
    }

    #[test]
    fn timeline_sessions_are_clipped_sorted_and_categorized() {
        let (_dir, db) = test_db();
        // "Focus", not "Work": the initial schema seeds a default "Work"
        // category, and names are unique.
        let focus = db
            .create_category("Focus", "#16a34a", "productive")
            .unwrap();
        db.create_categorization_rule(1, "Code", "", "", focus.id)
            .unwrap();

        // Three sessions inside one day window, inserted out of order on
        // purpose — the query sorts, not the insert order.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T13:00:00Z",
            "2026-01-01T13:20:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T10:45:00Z",
            false,
        ))
        .unwrap();
        // An idle session is part of the timeline (styled apart, not hidden).
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:45:00Z",
            true,
        ))
        .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let sessions = db.get_timeline_sessions(start, end).unwrap();

        assert_eq!(sessions.len(), 3);
        // Ordered by clipped start, regardless of insert order.
        assert_eq!(sessions[0].app_name, "Code");
        assert_eq!(
            sessions[0].start_ms,
            ts("2026-01-01T09:00:00Z").timestamp_millis()
        );
        assert_eq!(
            sessions[0].end_ms,
            ts("2026-01-01T10:45:00Z").timestamp_millis()
        );
        assert_eq!(sessions[0].title, "Code title");
        assert!(!sessions[0].is_idle);
        assert_eq!(
            sessions[0].category, "Focus",
            "matched by the categorization rule"
        );
        assert_eq!(sessions[1].app_name, "Firefox");
        assert!(sessions[1].is_idle, "idle rows are included, not filtered");
        assert_eq!(
            sessions[1].category, "Uncategorized",
            "no rule matches Firefox"
        );
        assert_eq!(sessions[2].app_name, "Firefox");
        assert!(!sessions[2].is_idle);
    }

    #[test]
    fn timeline_sessions_straddling_a_window_boundary_are_clipped() {
        let (_dir, db) = test_db();
        // 23:00 → 01:00 straddles the window start: only the 00:00–01:00
        // part belongs to this window.
        db.insert_activity_entry(&entry(
            "Code",
            "2025-12-31T23:00:00Z",
            "2026-01-01T01:00:00Z",
            false,
        ))
        .unwrap();
        // A session ending exactly at the window start touches the boundary
        // without overlapping: it must drop out.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2025-12-31T22:00:00Z",
            "2026-01-01T00:00:00Z",
            false,
        ))
        .unwrap();
        // 23:00 → 01:00 the next day straddles the window END: only the
        // 23:00–00:00 part belongs to this window, and the clipped end is
        // the window end, not the session's real end.
        db.insert_activity_entry(&entry(
            "Chat",
            "2026-01-01T23:00:00Z",
            "2026-01-02T01:00:00Z",
            false,
        ))
        .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let sessions = db.get_timeline_sessions(start, end).unwrap();

        assert_eq!(
            sessions.len(),
            2,
            "both straddling rows appear once; boundary-touching rows drop out"
        );
        assert_eq!(sessions[0].app_name, "Code");
        assert_eq!(sessions[0].start_ms, start, "clipped to the window start");
        assert_eq!(
            sessions[0].end_ms,
            ts("2026-01-01T01:00:00Z").timestamp_millis()
        );
        assert_eq!(sessions[1].app_name, "Chat");
        assert_eq!(
            sessions[1].start_ms,
            ts("2026-01-01T23:00:00Z").timestamp_millis()
        );
        assert_eq!(
            sessions[1].end_ms, end,
            "clipped to the window end, not the session's real end"
        );
    }

    #[test]
    fn timeline_sessions_empty_or_inverted_range_is_empty() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:30:00Z",
            false,
        ))
        .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        assert!(
            db.get_timeline_sessions(start, start).unwrap().is_empty(),
            "empty range"
        );
        assert!(
            db.get_timeline_sessions(end, start).unwrap().is_empty(),
            "inverted range"
        );
    }

    #[test]
    fn timeline_sessions_treat_a_null_is_idle_flag_as_active() {
        let (_dir, db) = test_db();
        // Hand-crafted row with a NULL `is_idle` flag, as in the dashboard
        // partition test: outside the app's write path the column can hold
        // NULL, and the timeline must not crash or guess.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:30:00',
                    'mystery', 'C:\\Program Files\\Mystery\\mystery.exe', 'Mystery', NULL, false, NULL, 1, false
                )",
                params![],
            )
            .unwrap();

        let start = ts("2026-01-01T00:00:00Z").timestamp_millis();
        let end = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let sessions = db.get_timeline_sessions(start, end).unwrap();

        assert_eq!(sessions.len(), 1);
        assert!(
            !sessions[0].is_idle,
            "NULL counts as active, like the dashboard partition"
        );
        assert_eq!(sessions[0].category, "Uncategorized");
        // The raw insert set id = 1: it travels with the session so the UI
        // can key rows unambiguously.
        assert_eq!(sessions[0].id, 1);
    }

    // -----------------------------------------------------------------
    // Calendar daily totals (roadmap item 25)
    // -----------------------------------------------------------------

    #[test]
    fn daily_totals_clip_sessions_to_each_day_window() {
        let (_dir, db) = test_db();
        // Three day windows: Jan 1, Jan 2, Jan 3, the last one ending at
        // the exclusive Jan 4 boundary.
        let day_starts = vec![
            ts("2026-01-01T00:00:00Z").timestamp_millis(),
            ts("2026-01-02T00:00:00Z").timestamp_millis(),
            ts("2026-01-03T00:00:00Z").timestamp_millis(),
        ];
        let end_ms = ts("2026-01-04T00:00:00Z").timestamp_millis();

        // Straddles the Jan 1 / Jan 2 boundary: 23:00–01:00 contributes one
        // hour to each side.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T23:00:00Z",
            "2026-01-02T01:00:00Z",
            false,
        ))
        .unwrap();
        // Entirely within Jan 1.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:30:00Z",
            false,
        ))
        .unwrap();
        // Straddles the Jan 2 / Jan 3 boundary: 30 minutes on each side.
        db.insert_activity_entry(&entry(
            "Chat",
            "2026-01-02T23:30:00Z",
            "2026-01-03T00:30:00Z",
            false,
        ))
        .unwrap();
        // Idle time counts in the day's total, like the dashboard's tile.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-03T12:00:00Z",
            "2026-01-03T12:15:00Z",
            true,
        ))
        .unwrap();

        let totals = db.get_daily_totals(&day_starts, end_ms).unwrap();

        assert_eq!(totals.len(), 3, "one row per requested day, in order");
        assert_eq!(totals[0].day_start_ms, day_starts[0]);
        assert_eq!(
            totals[0].total_ms,
            90 * 60 * 1000,
            "30m in-day + the 23:00–00:00 part of the straddling session"
        );
        assert_eq!(totals[1].day_start_ms, day_starts[1]);
        assert_eq!(
            totals[1].total_ms,
            90 * 60 * 1000,
            "the 00:00–01:00 part + the 23:30–00:00 part of Chat"
        );
        assert_eq!(totals[2].day_start_ms, day_starts[2]);
        assert_eq!(
            totals[2].total_ms,
            45 * 60 * 1000,
            "the 00:00–00:30 part of Chat + 15m idle"
        );
    }

    #[test]
    fn daily_totals_include_days_without_activity_as_zero() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:30:00Z",
            false,
        ))
        .unwrap();

        let day_starts = vec![
            ts("2026-01-01T00:00:00Z").timestamp_millis(),
            ts("2026-01-02T00:00:00Z").timestamp_millis(),
            ts("2026-01-03T00:00:00Z").timestamp_millis(),
        ];
        let end_ms = ts("2026-01-04T00:00:00Z").timestamp_millis();
        let totals = db.get_daily_totals(&day_starts, end_ms).unwrap();

        assert_eq!(
            totals.len(),
            3,
            "the LEFT JOIN keeps every requested day, empty ones included"
        );
        assert_eq!(totals[0].total_ms, 30 * 60 * 1000);
        assert_eq!(totals[1].total_ms, 0, "a day with no rows still appears");
        assert_eq!(totals[2].total_ms, 0);
    }

    #[test]
    fn daily_totals_guard_degenerate_inputs_and_count_null_flags() {
        let (_dir, db) = test_db();
        // Hand-crafted row with a NULL `is_idle`: recorded time is recorded
        // time either way, so it lands in the day's total.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:30:00',
                    'mystery', 'C:\\Program Files\\Mystery\\mystery.exe', 'Mystery', NULL, false, NULL, 1, false
                )",
                params![],
            )
            .unwrap();

        let day_starts = vec![ts("2026-01-01T00:00:00Z").timestamp_millis()];
        let end_ms = ts("2026-01-02T00:00:00Z").timestamp_millis();
        let totals = db.get_daily_totals(&day_starts, end_ms).unwrap();
        assert_eq!(totals.len(), 1);
        assert_eq!(totals[0].total_ms, 30 * 60 * 1000);

        assert!(
            db.get_daily_totals(&[], end_ms).unwrap().is_empty(),
            "no days requested yields no rows"
        );
        let inverted = db.get_daily_totals(&day_starts, day_starts[0]).unwrap_err();
        assert!(
            inverted
                .to_string()
                .contains("must be after the last day start"),
            "unexpected error: {inverted}"
        );
    }

    // ---- Trends (roadmap item 27) ----
    // The trends query is deliberately timezone-free: it returns the
    // whole tracked sessions of the window and the frontend buckets them
    // by local hour and day of week with the machine's clock (see
    // database/trends.rs and DECISIONS.md). Sessions go in through the
    // entry API (UTC `DateTime<Utc>` stored as naive timestamps, which
    // `epoch_ms` reads back as UTC instants — the convention every
    // aggregate test relies on), and windows are client-computed epoch
    // milliseconds, like every other aggregate.

    #[test]
    fn trends_sessions_are_whole_ordered_and_window_bounded() {
        let (_dir, db) = test_db();
        // Inserted out of chronological order on purpose: the query must
        // return them ordered by start time, not by row id.
        db.insert_activity_entry(&entry(
            "Late",
            "2026-01-01T15:00:00Z",
            "2026-01-01T15:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Early",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:10:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Middle",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:20:00Z",
            false,
        ))
        .unwrap();
        // Half-open window bounds: a session starting exactly at the
        // window's start is in, one starting exactly at its end is out.
        db.insert_activity_entry(&entry(
            "AtStart",
            "2026-01-01T00:00:00Z",
            "2026-01-01T00:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "AtEnd",
            "2026-01-02T00:00:00Z",
            "2026-01-02T00:30:00Z",
            false,
        ))
        .unwrap();
        // A tracked session starting *before* the window is left to the
        // timeline/calendar, which clip; trends only count starts inside.
        db.insert_activity_entry(&entry(
            "Straddler",
            "2025-12-31T23:00:00Z",
            "2026-01-01T01:00:00Z",
            false,
        ))
        .unwrap();
        // A session starting inside but ending after the window keeps
        // its full length — trends never clip.
        db.insert_activity_entry(&entry(
            "Overnight",
            "2026-01-01T23:50:00Z",
            "2026-01-02T00:20:00Z",
            false,
        ))
        .unwrap();

        let sessions = db
            .get_trends_sessions(
                epoch_ms("2026-01-01T00:00:00Z"),
                epoch_ms("2026-01-02T00:00:00Z"),
            )
            .unwrap();

        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(
            apps,
            vec!["AtStart", "Early", "Middle", "Late", "Overnight"],
            "ordered by start time; window bounds and pre-window starts excluded"
        );
        assert_eq!(sessions[0].start_ms, epoch_ms("2026-01-01T00:00:00Z"));
        assert_eq!(sessions[0].duration_ms, 5 * 60 * 1000);
        assert_eq!(sessions[4].duration_ms, 30 * 60 * 1000, "never clipped");
        assert_eq!(sessions[4].title, "Overnight title");
    }

    #[test]
    fn trends_breaks_start_time_ties_by_id() {
        let (_dir, db) = test_db();
        // Hand-crafted rows sharing one start time, inserted in an order
        // *opposite* to their ids: a scan that returned rows in insertion
        // order would put "LateId" first, so only a real `ORDER BY
        // start_time, id` tiebreak yields "EarlyId" before "LateId". This
        // is the half of the ordering contract the frontend's deterministic
        // focus-block and switch-chain ordering rests on.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 09:00:00', '2026-01-01 09:10:00',
                    'tie', 'C:\\Program Files\\Tie\\tie.exe', 'LateId', false, false, NULL, 5, false
                )",
                params![],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 09:00:00', '2026-01-01 09:10:00',
                    'tie', 'C:\\Program Files\\Tie\\tie.exe', 'EarlyId', false, false, NULL, 3, false
                )",
                params![],
            )
            .unwrap();

        let sessions = db
            .get_trends_sessions(
                epoch_ms("2026-01-01T00:00:00Z"),
                epoch_ms("2026-01-02T00:00:00Z"),
            )
            .unwrap();
        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(
            apps,
            vec!["EarlyId", "LateId"],
            "equal start times are ordered by id, not insertion order"
        );
    }

    #[test]
    fn trends_only_count_tracked_sessions() {
        let (_dir, db) = test_db();
        // Active: counts.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:10:00Z",
            false,
        ))
        .unwrap();
        // Idle without audio: not tracked, excluded everywhere.
        db.insert_activity_entry(&entry(
            "Lock",
            "2026-01-01T10:00:00Z",
            "2026-01-01T11:00:00Z",
            true,
        ))
        .unwrap();
        // Idle *with* audio: the audio predicate makes it tracked.
        let mut audio = entry(
            "Music",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:30:00Z",
            true,
        );
        audio.is_audio_playing = true;
        db.insert_activity_entry(&audio).unwrap();
        // A row with no end time can never be a session — excluded even
        // though it starts in the window (hand-crafted: the entry API
        // always has an end; a distinct id keeps it out of the way).
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 14:00:00', NULL,
                    'open', 'C:\\Program Files\\Open\\open.exe', 'OpenApp', false, false, NULL, 100, false
                )",
                params![],
            )
            .unwrap();

        let sessions = db
            .get_trends_sessions(
                epoch_ms("2026-01-01T00:00:00Z"),
                epoch_ms("2026-01-02T00:00:00Z"),
            )
            .unwrap();

        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(
            apps,
            vec!["Code", "Music"],
            "idle-without-audio and end-less rows leak in nowhere"
        );
        assert_eq!(sessions[1].duration_ms, 30 * 60 * 1000);
    }

    #[test]
    fn trends_excludes_rows_with_a_null_is_idle_flag() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:10:00Z",
            false,
        ))
        .unwrap();
        // Hand-crafted row with a NULL idle flag (the entry API always sets
        // it): the raw predicate `(is_idle = 0 OR is_audio_playing = 1)`
        // evaluates to NULL for it, so it is excluded — the documented
        // divergence from the timeline/dashboard-split COALESCE choice,
        // see database/trends.rs.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:30:00',
                    'null-flag', 'C:\\Program Files\\Null\\null.exe', 'NullFlag', NULL, false, NULL, 200, false
                )",
                params![],
            )
            .unwrap();

        let sessions = db
            .get_trends_sessions(
                epoch_ms("2026-01-01T00:00:00Z"),
                epoch_ms("2026-01-02T00:00:00Z"),
            )
            .unwrap();
        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(
            apps,
            vec!["Code"],
            "a NULL idle flag matches neither side of the raw predicate"
        );
    }

    #[test]
    fn trends_sessions_empty_or_inverted_window_is_empty() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "App",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:30:00Z",
            false,
        ))
        .unwrap();
        let day = epoch_ms("2026-01-01T00:00:00Z");
        let next = epoch_ms("2026-01-02T00:00:00Z");

        // Empty window, inverted window and a window that simply holds no
        // rows: the SQL predicate covers all three, nothing matches.
        assert!(
            db.get_trends_sessions(next, next).unwrap().is_empty(),
            "an empty window matches nothing"
        );
        assert!(
            db.get_trends_sessions(next, day).unwrap().is_empty(),
            "an inverted window matches nothing"
        );
        assert!(
            db.get_trends_sessions(
                epoch_ms("2026-02-01T00:00:00Z"),
                epoch_ms("2026-02-02T00:00:00Z"),
            )
            .unwrap()
            .is_empty(),
            "a window without rows matches nothing"
        );
    }

    // ---- Per-app and per-category details (roadmap item 28) ----
    // Both detail queries share the trends session contract (whole,
    // tracked, timezone-free, ordered by (start_time, id)) narrowed to
    // one app or one category id; the client buckets by local day.

    #[test]
    fn app_sessions_are_filtered_whole_and_ordered() {
        let (_dir, db) = test_db();
        // Interleaved apps, inserted out of chronological order.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T15:00:00Z",
            "2026-01-01T15:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T16:00:00Z",
            "2026-01-01T16:10:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:20:00Z",
            false,
        ))
        .unwrap();
        // Idle without audio for the requested app: not tracked.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T11:00:00Z",
            "2026-01-01T12:00:00Z",
            true,
        ))
        .unwrap();
        // Starts before the window: trends-style exclusion, no clipping.
        db.insert_activity_entry(&entry(
            "Code",
            "2025-12-31T23:00:00Z",
            "2026-01-01T01:00:00Z",
            false,
        ))
        .unwrap();
        // Starts inside but ends after the window: full duration kept.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T23:50:00Z",
            "2026-01-02T00:30:00Z",
            false,
        ))
        .unwrap();
        // Starts exactly at the window end: the half-open upper bound
        // (start_time < ?2) excludes it.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-02T00:00:00Z",
            "2026-01-02T00:20:00Z",
            false,
        ))
        .unwrap();
        // NULL is_idle: matches neither branch of the tracked predicate
        // (is_idle = 0 OR is_audio_playing = 1), so it is excluded.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:30:00',
                    'null-idle', 'C:\\Code\\code.exe', 'Code', NULL, false, NULL, 20, false
                )",
                params![],
            )
            .unwrap();

        let sessions = db
            .get_app_sessions(
                "Code",
                epoch_ms("2026-01-01T00:00:00Z"),
                epoch_ms("2026-01-02T00:00:00Z"),
            )
            .unwrap();

        let durations_ms: Vec<i64> = sessions.iter().map(|s| s.duration_ms).collect();
        assert_eq!(
            durations_ms,
            vec![20 * 60 * 1000, 30 * 60 * 1000, 40 * 60 * 1000],
            "only the requested app's tracked sessions inside the half-open window, ordered by start, never clipped"
        );
        assert!(
            sessions.iter().all(|s| s.app_name == "Code"),
            "no other app's row leaks in"
        );

        // The shared window contract applies too: an empty or inverted
        // window matches nothing.
        let next = epoch_ms("2026-01-02T00:00:00Z");
        assert!(db.get_app_sessions("Code", next, next).unwrap().is_empty());
        assert!(db
            .get_app_sessions("Code", next, epoch_ms("2026-01-01T00:00:00Z"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn category_sessions_filter_by_id_and_exclude_null_category() {
        let (_dir, db) = test_db();
        // Entry-API rows carry no category (category_id stays NULL).
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:30:00Z",
            false,
        ))
        .unwrap();
        // Hand-crafted rows in two categories (the entry API does not set
        // category_id), plus one idle-without-audio row in category 7.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 12:00:00', '2026-01-01 12:20:00',
                    'cat-work', 'C:\\Program Files\\Work\\work.exe', 'WorkApp', false, false, 7, 10, false
                )",
                params![],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 12:30:00', '2026-01-01 12:40:00',
                    'cat-work-idle', 'C:\\Program Files\\Work\\work.exe', 'WorkApp', true, false, 7, 11, false
                )",
                params![],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 13:00:00', '2026-01-01 13:15:00',
                    'cat-other', 'C:\\Program Files\\Other\\other.exe', 'OtherApp', false, false, 8, 12, false
                )",
                params![],
            )
            .unwrap();

        let day = epoch_ms("2026-01-01T00:00:00Z");
        let next = epoch_ms("2026-01-02T00:00:00Z");

        let sessions = db.get_category_sessions(7, day, next).unwrap();
        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(
            apps,
            vec!["WorkApp"],
            "only category 7's tracked rows — no NULL-category rows, no other category, no idle-without-audio"
        );
        assert_eq!(sessions[0].duration_ms, 20 * 60 * 1000);

        let sessions = db.get_category_sessions(8, day, next).unwrap();
        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(apps, vec!["OtherApp"], "category 8 sees only its own rows");

        // A category id with no rows, and an empty window: nothing.
        assert!(db.get_category_sessions(9, day, next).unwrap().is_empty());
        assert!(db.get_category_sessions(7, next, next).unwrap().is_empty());
    }

    // ---- Search (roadmap item 29) ----
    // The search query binds the term as a parameter, escapes the LIKE
    // metacharacters and declares `ESCAPE '\'`, so a term is matched
    // literally and case-insensitively and can never reach the SQL text.
    // Only tracked time is searched, like every analytical surface.

    /// The common case of [`raw_row`]: a tracked row with a custom title
    /// and no audio (the entry API derives `"{app} title"`, and the
    /// search tests need real title variety).
    fn raw_entry(db: &Database, start: &str, end: Option<&str>, title: &str, app: &str, id: i64) {
        raw_row(db, start, end, title, app, false, false, id);
    }

    /// A hand-crafted positional INSERT with full control over every
    /// column. Column order of `activityRecords`: start_time, end_time,
    /// title, process_path, app_name, is_idle, is_audio_playing,
    /// category_id, id, manual.
    #[allow(clippy::too_many_arguments)]
    fn raw_row(
        db: &Database,
        start: &str,
        end: Option<&str>,
        title: &str,
        app: &str,
        is_idle: bool,
        is_audio_playing: bool,
        id: i64,
    ) {
        let end_sql = match end {
            Some(end) => format!("'{end}'"),
            None => "NULL".to_string(),
        };
        let safe_title = title.replace('\'', "''");
        let sql = format!(
            "INSERT INTO activityRecords VALUES (
                '{start}', {end_sql},
                '{safe_title}', 'C:\\Program Files\\{app}\\{app}.exe', '{app}',
                {is_idle}, {is_audio_playing}, NULL, {id}, false
            )",
        );
        db.conn.execute(sql.as_str(), params![]).unwrap();
    }

    /// Runs a search and returns just the titles, most recent first.
    fn search_titles(db: &Database, term: &str) -> Vec<String> {
        db.search_activity(term, 50)
            .unwrap()
            .into_iter()
            .map(|session| session.title)
            .collect()
    }

    #[test]
    fn search_matches_app_and_title_case_insensitively_and_nothing_else() {
        let (_dir, db) = test_db();
        // App-name match via the entry API (its title "Code title"
        // contains the term too — one row, one match).
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        // Title-only matches, inserted out of chronological order.
        raw_entry(
            &db,
            "2026-01-01 11:00:00",
            Some("2026-01-01 11:20:00"),
            "Meeting Notes - Q3",
            "Obsidian",
            100,
        );
        raw_entry(
            &db,
            "2026-01-01 12:00:00",
            Some("2026-01-01 12:10:00"),
            "meeting notes",
            "Obsidian",
            101,
        );
        // Idle without audio that matches the term: not tracked.
        raw_row(
            &db,
            "2026-01-01 13:00:00",
            Some("2026-01-01 14:00:00"),
            "code review",
            "Code",
            true,
            false,
            102,
        );
        // No end time: never a completed session.
        raw_row(
            &db,
            "2026-01-01 15:00:00",
            None,
            "code open",
            "Code",
            false,
            false,
            103,
        );
        // Idle WITH audio that matches the term: tracked time.
        raw_row(
            &db,
            "2026-01-01 16:00:00",
            Some("2026-01-01 16:05:00"),
            "lo-fi code radio",
            "Spotify",
            true,
            true,
            104,
        );

        // Case-insensitive on the title; nothing else matches "notes".
        let sessions = db.search_activity("notes", 50).unwrap();
        let titles: Vec<&str> = sessions.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(
            titles,
            vec!["meeting notes", "Meeting Notes - Q3"],
            "case-insensitive title substring, most recent first"
        );
        assert_eq!(sessions[0].duration_ms, 10 * 60 * 1000);

        // An upper-case term matches the app name too; the idle-without-
        // audio row and the row without an end time never show up.
        let sessions = db.search_activity("CODE", 50).unwrap();
        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(
            apps,
            vec!["Spotify", "Code"],
            "tracked rows only, most recent first"
        );
        assert_eq!(sessions[1].start_ms, epoch_ms("2026-01-01T09:00:00Z"));

        // A term that matches nothing anywhere.
        assert!(db.search_activity("chrome", 50).unwrap().is_empty());
    }

    #[test]
    fn search_matches_like_metacharacters_literally() {
        let (_dir, db) = test_db();
        // Same start time on every row, so the ordering is decided by
        // the `id DESC` tie-break: 204, 203, 202, 201, 200.
        raw_entry(
            &db,
            "2026-01-01 09:00:00",
            Some("2026-01-01 09:30:00"),
            "Revenue 100%",
            "Sheets",
            200,
        );
        raw_entry(
            &db,
            "2026-01-01 09:00:00",
            Some("2026-01-01 09:15:00"),
            "50% off",
            "Sheets",
            201,
        );
        raw_entry(
            &db,
            "2026-01-01 09:00:00",
            Some("2026-01-01 09:10:00"),
            "no percent here",
            "Docs",
            202,
        );
        raw_entry(
            &db,
            "2026-01-01 09:00:00",
            Some("2026-01-01 09:20:00"),
            "file_2026.txt",
            "Docs",
            203,
        );
        raw_entry(
            &db,
            "2026-01-01 09:00:00",
            Some("2026-01-01 09:05:00"),
            "back\\slash",
            "Docs",
            204,
        );

        assert_eq!(
            search_titles(&db, "%"),
            vec!["50% off", "Revenue 100%"],
            "a bare % is a literal percent sign, not a wildcard"
        );
        assert_eq!(
            search_titles(&db, "_"),
            vec!["file_2026.txt"],
            "a bare _ is a literal underscore, not a single-character wildcard"
        );
        assert_eq!(search_titles(&db, "100%"), vec!["Revenue 100%"]);
        assert_eq!(search_titles(&db, "file_2026.txt"), vec!["file_2026.txt"]);
        assert_eq!(
            search_titles(&db, "back\\slash"),
            vec!["back\\slash"],
            "a backslash in the term is matched literally"
        );
        assert_eq!(
            search_titles(&db, "\\"),
            vec!["back\\slash"],
            "a lone backslash is an escaped literal character, not an error"
        );
        assert_eq!(
            search_titles(&db, "no percent"),
            vec!["no percent here"],
            "a plain multi-word term matches its substring literally"
        );
    }

    #[test]
    fn search_terms_cannot_inject_sql_and_leave_the_database_intact() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:30:00Z",
            false,
        ))
        .unwrap();
        raw_entry(
            &db,
            "2026-01-01 10:00:00",
            Some("2026-01-01 10:30:00"),
            "safe title",
            "Notepad",
            300,
        );

        // Classic injection strings, metacharacter bombs and quote pairs:
        // every one is a *literal* term, none matches anything, and none
        // errors — the term never reaches the SQL text.
        for term in [
            "'; DROP TABLE activityRecords; --",
            "\" OR 1=1; --",
            "' OR '1'='1",
            "%'; DELETE FROM activityRecords WHERE '1'='1",
            "100%; _ \\ ''",
        ] {
            assert!(
                db.search_activity(term, 50).unwrap().is_empty(),
                "term {term:?} must match nothing literally"
            );
        }

        // The database is intact: the table still answers queries and
        // the normal search still works.
        assert_eq!(search_titles(&db, "safe"), vec!["safe title"]);
        let sessions = db.search_activity("cod", 50).unwrap();
        let apps: Vec<&str> = sessions.iter().map(|s| s.app_name.as_str()).collect();
        assert_eq!(apps, vec!["Code"]);
        assert_eq!(db.schema_version().unwrap(), 11);
    }

    #[test]
    fn search_empty_or_whitespace_term_matches_nothing() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T09:00:00Z",
            "2026-01-01T09:30:00Z",
            false,
        ))
        .unwrap();
        assert!(db.search_activity("", 50).unwrap().is_empty(), "empty term");
        assert!(
            db.search_activity("   ", 50).unwrap().is_empty(),
            "whitespace term"
        );
        assert!(
            db.search_activity("\t\n", 50).unwrap().is_empty(),
            "control-character term"
        );
        // The table is untouched and a normal search still works.
        assert_eq!(search_titles(&db, "cod"), vec!["Code title"]);
        // The term is trimmed first, so padded input — e.g. a deep link
        // like /search?q=%20code%20 — behaves exactly like the trimmed
        // term the submit path sends.
        assert_eq!(search_titles(&db, "  cod  "), vec!["Code title"]);
    }

    #[test]
    fn search_orders_most_recent_first_and_honors_the_limit() {
        let (_dir, db) = test_db();
        raw_entry(
            &db,
            "2026-01-01 13:00:00",
            Some("2026-01-01 13:30:00"),
            "alpha 5",
            "Proj",
            401,
        );
        raw_entry(
            &db,
            "2026-01-01 12:00:00",
            Some("2026-01-01 12:30:00"),
            "alpha 4",
            "Proj",
            402,
        );
        raw_entry(
            &db,
            "2026-01-01 11:00:00",
            Some("2026-01-01 11:30:00"),
            "alpha 3",
            "Proj",
            403,
        );
        let titles: Vec<String> = db
            .search_activity("alpha", 2)
            .unwrap()
            .into_iter()
            .map(|s| s.title)
            .collect();
        assert_eq!(
            titles,
            vec!["alpha 5", "alpha 4"],
            "most recent first, capped by the limit"
        );

        // Same start time: the tie breaks on id, descending.
        raw_entry(
            &db,
            "2026-01-01 10:00:00",
            Some("2026-01-01 10:05:00"),
            "tie a",
            "Proj",
            500,
        );
        raw_entry(
            &db,
            "2026-01-01 10:00:00",
            Some("2026-01-01 10:05:00"),
            "tie b",
            "Proj",
            501,
        );
        assert_eq!(
            search_titles(&db, "tie"),
            vec!["tie b", "tie a"],
            "equal start times order by id, descending"
        );

        assert!(
            db.search_activity("alpha", 0).unwrap().is_empty(),
            "limit 0 caps the result to nothing"
        );
        assert!(
            db.search_activity("alpha", -5).unwrap().is_empty(),
            "a negative limit is clamped to zero, not an engine error"
        );
    }

    #[test]
    fn fresh_database_records_schema_version() {
        let (_dir, db) = test_db();
        assert_eq!(db.schema_version().unwrap(), 11);
    }

    #[test]
    fn legacy_database_is_migrated_without_data_loss() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("legacy.duckdb");

        // Build a database the way commit 972ed6a832eaf3f1c3bef85abcfc8a3f63b3af6b
        // ("IA start") would have left it: that commit's `initialize_database`
        // created the baseline tables and the start-time index, with no
        // schema_meta at all. ROADMAP item 48: this is the only legacy
        // database the migration system needs to support, so the fixture
        // mirrors its DDL (the old commit's `IF NOT EXISTS` clauses are
        // no-ops here — the fixture starts from a fresh file).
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
                "CREATE INDEX IF NOT EXISTS idx_start_time ON activityRecords(start_time)",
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

        // Opening with the current code migrates the file in place: v1 adds
        // the bookkeeping, v2 adds the settings table, v3 adds the categories
        // table (with the default categories seeded), v4 adds the
        // categorization rules and the `category_id` link column, v5 adds
        // the categories' productivity level, v6 adds the entry ids,
        // projects, tags and their link tables, v7 adds the `manual`
        // flag for hand-made entries, v8 adds the goals table, v9 adds
        // `goals.created_at` (roadmap item 33), v10 adds the
        // `goal_notifications` claim table (roadmap item 34) and v11 adds
        // the `daily_summaries` claim table (roadmap item 37).
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);

        // The legacy index survived migrate_v1's `CREATE INDEX IF NOT
        // EXISTS`: re-creating an index that already exists must neither
        // fail (the open above proves that) nor duplicate it.
        let index_count: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM duckdb_indexes()
                 WHERE table_name = 'activityRecords' AND index_name = 'idx_start_time'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(index_count, 1, "the legacy index must survive exactly once");

        // Every pre-existing row survived the migration.
        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "OldApp");
        assert_eq!(latest.title, "old title");

        // v6 backfilled the legacy row's id from its rowid: no row is left
        // without one, and the id works as a link target right away.
        let missing_ids: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM activityRecords WHERE id IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            missing_ids, 0,
            "the v6 backfill must give every legacy row an id"
        );
        let legacy_id: i64 = db
            .conn
            .query_row(
                "SELECT id FROM activityRecords WHERE app_name = 'OldApp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let tag = db.create_tag("legacy-check").unwrap();
        db.set_entry_tags(legacy_id, &[tag.id]).unwrap();
        assert_eq!(db.entries_for_tag(tag.id).unwrap().len(), 1);

        // The migrated schema is fully usable: new writes and reads work.
        db.insert_activity_entry(&entry(
            "NewApp",
            "2026-01-02T09:00:00Z",
            "2026-01-02T09:10:00Z",
            false,
        ))
        .unwrap();
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "NewApp");

        // Re-opening is stable: version stays 11, nothing is duplicated.
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM activityRecords", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2, "migration must not duplicate or drop rows");
        // The v3 defaults were seeded by the upgrade and survive re-opening
        // without duplication: the version guard must not re-run migrate_v3.
        assert_eq!(db.list_categories().unwrap().len(), 6);

        // The v4 column exists and the pre-existing row has no category:
        // the migration must not invent one.
        let legacy_category: Option<i64> = db
            .conn
            .query_row(
                "SELECT category_id FROM activityRecords WHERE app_name = 'OldApp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy_category, None);

        // The version guard must also not re-run the migrations: exactly one
        // bookkeeping row per applied version (v1 + v2 + v3 + v4 + v5 + v6
        // + v7 + v8 + v9 + v10 + v11).
        // (MAX() would hide duplicates, so count explicitly; the PRIMARY KEY
        // on schema_meta.version makes this fail loudly too.)
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", [], |row| row.get(0))
            .unwrap();
        assert_eq!(meta_rows, 11, "re-open must not duplicate schema_meta rows");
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
        assert_eq!(db.schema_version().unwrap(), 11);

        // The retried migration created everything that was missing, and v2
        // through v11 then applied on top of it.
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
        assert_eq!(meta_rows, 11);
    }

    #[test]
    fn migrations_retry_when_the_bookkeeping_rows_are_missing() {
        // Simulate bookkeeping loss after the schema landed (e.g. a crash
        // between a migration's DDL and its INSERT, plus later migrations):
        // the full v2–v11 schemas exist, but schema_meta still says
        // version 1. The next open must retry them safely — CREATE TABLE IF
        // NOT EXISTS is a no-op, the v3 default seeding skips existing rows,
        // the v4–v7 column checks skip the existing columns, the v9 column
        // check skips the existing column, the INSERTs land
        // once — and keep all data. (If only version 2's row were removed,
        // MAX(version) would still be 11 and nothing would retry, so every
        // row above v1 goes.)
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bookkeeping-partial.duckdb");
        {
            let db = Database::open(&path).unwrap();
            db.insert_activity_entry(&entry(
                "Survivor",
                "2026-01-01T08:00:00Z",
                "2026-01-01T08:05:00Z",
                false,
            ))
            .unwrap();
            // A user-set productivity level before the rollback: the retried
            // v5 backfill must not reset it (it only fills NULLs).
            db.conn
                .execute(
                    "UPDATE categories SET productivity_level = 'productive' WHERE id = 1",
                    params![],
                )
                .unwrap();
            // Roll the bookkeeping back: both schemas stay, their version
            // rows are removed.
            db.conn
                .execute("DELETE FROM schema_meta WHERE version >= 2", params![])
                .unwrap();
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        assert_eq!(
            db.get_latest_entry().unwrap().unwrap().app_name,
            "Survivor",
            "the retry must not touch existing rows"
        );
        // The retried v3 seeding did not duplicate the defaults, and the
        // retried v5 backfill left the user-set level alone.
        let categories = db.list_categories().unwrap();
        assert_eq!(categories.len(), 6);
        assert_eq!(
            categories
                .iter()
                .find(|c| c.id == 1)
                .unwrap()
                .productivity_level,
            "productive",
            "the v5 backfill only fills NULLs — a user-set level survives"
        );
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", [], |row| row.get(0))
            .unwrap();
        assert_eq!(meta_rows, 11);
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
    fn settings_roundtrip_persists_across_reopen() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("settings.duckdb");

        // A fresh database has no settings row: the defaults apply.
        let db = Database::open(&path).unwrap();
        assert_eq!(db.get_settings().unwrap(), Settings::default());

        let custom = Settings {
            active_window_tracking: false,
            idle_timeout_seconds: 90,
            excluded_apps: vec!["Spotify.exe".to_string(), "Calculator.exe".to_string()],
            excluded_title_patterns: vec!["confidential".to_string()],
            record_window_titles: false,
            fullscreen_and_audio_count_as_active: true,
            retention_days: 30,
        };
        db.set_settings(&custom).unwrap();
        assert_eq!(db.get_settings().unwrap(), custom);

        // Re-saving replaces the document (upsert), it does not duplicate.
        let updated = Settings {
            active_window_tracking: true,
            idle_timeout_seconds: 600,
            excluded_apps: vec![],
            excluded_title_patterns: vec![],
            record_window_titles: true,
            fullscreen_and_audio_count_as_active: false,
            retention_days: 7,
        };
        db.set_settings(&updated).unwrap();
        assert_eq!(db.get_settings().unwrap(), updated);

        // The document is really persisted: a re-open sees it.
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.get_settings().unwrap(), updated);

        // Still exactly one settings row.
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM app_settings", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 1, "saving settings must upsert, not duplicate");
    }

    /// The "upgrade an old database" test required for schema changes: a v1
    /// database (as written by the previous release) opens at the current
    /// schema with every pre-existing row intact, and the features added by
    /// the later migrations (settings, categories, categorization rules)
    /// usable.
    #[test]
    fn v1_database_is_upgraded_without_data_loss() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v1.duckdb");

        // Build the database the way a v1-era release would have left it:
        // baseline tables, bookkeeping at version 1, one existing row.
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
                "CREATE INDEX idx_start_time ON activityRecords(start_time)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE icons_entries (process_path TEXT PRIMARY KEY, icon_path TEXT)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            conn.execute("INSERT INTO schema_meta VALUES (1)", params![])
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

        let db = Database::open(&path).unwrap();
        assert_eq!(
            db.schema_version().unwrap(),
            11,
            "v2 through v11 must apply on top of v1"
        );

        // Every pre-existing row survived.
        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "OldApp");
        assert_eq!(latest.title, "old title");

        // v1 did not re-run: exactly eleven bookkeeping rows (v1
        // through v11), no duplicates.
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", [], |row| row.get(0))
            .unwrap();
        assert_eq!(meta_rows, 11);

        // The v3 defaults were seeded by the upgrade, and the v5 level
        // column reads back as the neutral default on every one of them.
        let seeded = db.list_categories().unwrap();
        assert_eq!(seeded.len(), 6);
        assert!(
            seeded.iter().all(|c| c.productivity_level == "neutral"),
            "v5 backfill must level every pre-existing category"
        );

        // The v4 feature works on the upgraded database: the rules table is
        // usable and the pre-existing row simply has no category yet.
        assert!(db.list_categorization_rules().unwrap().is_empty());
        let legacy_category: Option<i64> = db
            .conn
            .query_row(
                "SELECT category_id FROM activityRecords WHERE app_name = 'OldApp'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(legacy_category, None);

        // The v2 feature works on the upgraded database: defaults first,
        // then a persisted round-trip.
        assert_eq!(db.get_settings().unwrap(), Settings::default());
        db.set_settings(&Settings {
            active_window_tracking: false,
            ..Default::default()
        })
        .unwrap();
        assert!(!db.get_settings().unwrap().active_window_tracking);
    }

    #[test]
    fn corrupt_settings_document_is_an_error_not_silent_defaults() {
        let (_dir, db) = test_db();
        db.conn
            .execute(
                "INSERT INTO app_settings(key, value) VALUES ('app', 'not json')",
                params![],
            )
            .unwrap();

        // A corrupt document must surface as an error: silently resetting to
        // defaults would discard whatever the user had configured.
        assert!(db.get_settings().is_err());

        // Writing over the corrupt document repairs it.
        db.set_settings(&Settings::default()).unwrap();
        assert_eq!(db.get_settings().unwrap(), Settings::default());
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

    /// Seeds the shared "year scale" performance fixture: 5-second samples
    /// every 210 seconds across ~365 days from 2025-01-01 over 50 apps —
    /// 150k rows, of which the `i % 4 = 0` quarter is flagged idle (never
    /// audio) and the `i % 4 = 2` quarter is flagged active-with-audio, so
    /// the tracked predicate `(is_idle = 0 OR is_audio_playing = 1)`
    /// keeps 75% of rows. Inserted in a single bulk statement: row-by-row
    /// inserts through `insert_entries` would measure the collector's write
    /// path instead of the read queries. The bulk insert carries explicit
    /// ids (the generate_series counter) so the fixture keeps the post-v6
    /// invariant every live row has an id — otherwise 150k NULL-id rows
    /// would outlive the migration that backfilled them. Returns how long
    /// the seed took; the aggregation test asserts it against its own
    /// insert budget.
    fn seed_year_scale_rows(db: &Database) -> std::time::Duration {
        let insert_start = std::time::Instant::now();
        db.conn
            .execute(
                "INSERT INTO activityRecords
                    (id, start_time, end_time, title, process_path, app_name, is_idle, is_audio_playing)
                SELECT
                    i,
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
        insert_start.elapsed()
    }

    /// Runs one query and asserts it stayed inside `budget`. These are
    /// regression guards, not benchmarks: on the 150k-row fixture every
    /// page query finishes in well under a second (observed 11–151 ms
    /// across runs on different machines), while the budgets are 2–5 s —
    /// more than an order of magnitude of headroom, so only a pathological
    /// plan (a missed index, an accidental O(n²) rewrite) can cross them
    /// and slow machines or a busy CI box never produce flaky failures.
    fn timed<T>(name: &str, budget: std::time::Duration, f: impl FnOnce() -> T) -> T {
        let start = std::time::Instant::now();
        let out = f();
        let elapsed = start.elapsed();
        eprintln!("[perf] {name}: {elapsed:?} on 150k rows");
        assert!(
            elapsed < budget,
            "{name} took {elapsed:?} on the 150k-row fixture (budget {budget:?})"
        );
        out
    }

    #[test]
    fn year_scale_aggregation_stays_fast() {
        let (_dir, db) = test_db();

        // A year of 5-second samples across 50 apps: 150k rows (see the
        // helper's doc for the fixture layout). This test is about
        // aggregation speed, so the seed budget is deliberately loose.
        let insert_elapsed = seed_year_scale_rows(&db);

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

    /// Roadmap item 44: every page query the UI issues at scale, timed on
    /// the 150k-row fixture. `year_scale_aggregation_stays_fast` already
    /// guards the grouped aggregation; this guards the rest — dashboard
    /// summary, timeline, trends, weekly report, search and one app's
    /// sessions. Each window is derived from the fixture's fixed anchor
    /// (2025-01-01T00:00:00Z), so nothing depends on "now". Alongside the
    /// budgets, exact result counts pin the fixture's arithmetic: a query
    /// that silently stops matching rows fails even while staying fast.
    #[test]
    fn page_queries_on_a_large_database_stay_fast() {
        let (_dir, db) = test_db();
        seed_year_scale_rows(&db);

        let anchor_ms = ts("2025-01-01T00:00:00Z").timestamp_millis();
        let day_ms: i64 = 86_400_000;
        let year_end_ms = anchor_ms + 365 * day_ms;

        // Dashboard: the heaviest page query — a full-year summary runs two
        // `time_split` scans (current and previous period) plus the grouped
        // app and category breakdowns — so it gets the loosest budget.
        let summary = timed(
            "get_dashboard_summary",
            std::time::Duration::from_secs(5),
            || db.get_dashboard_summary(anchor_ms, year_end_ms).unwrap(),
        );
        assert!(summary.total_ms > 0);
        assert!(summary.active_ms > 0);
        assert!(summary.idle_ms > 0);
        assert_eq!(summary.top_apps.len(), 50, "every app must appear");

        // Timeline: one day holds the first 411 samples (86,400 / 210
        // truncated); the last one still ends inside the window.
        let timeline = timed(
            "get_timeline_sessions",
            std::time::Duration::from_secs(2),
            || {
                db.get_timeline_sessions(anchor_ms, anchor_ms + day_ms)
                    .unwrap()
            },
        );
        assert_eq!(timeline.len(), 411);

        // Trends: 30 days = the first 12,342 samples, of which the 3,085
        // idle-without-audio rows drop out (9,257 tracked).
        let trends = timed(
            "get_trends_sessions",
            std::time::Duration::from_secs(2),
            || {
                db.get_trends_sessions(anchor_ms, anchor_ms + 30 * day_ms)
                    .unwrap()
            },
        );
        assert_eq!(trends.len(), 9_257);

        // Weekly report: seven day buckets from the anchor.
        let day_starts: Vec<i64> = (0..7).map(|d| anchor_ms + d * day_ms).collect();
        let weekly = timed(
            "get_weekly_report",
            std::time::Duration::from_secs(2),
            || {
                db.get_weekly_report(&day_starts, anchor_ms + 7 * day_ms)
                    .unwrap()
            },
        );
        assert_eq!(weekly.days.len(), 7);
        assert!(weekly.total_ms > 0);
        assert!(weekly.active_ms > 0);
        assert!(weekly.idle_ms > 0);

        // Search: "App12" matches exactly one app name, which contributes
        // 2,250 tracked rows (3,000 total, minus the 750 idle i % 4 = 0
        // ones), so the LIMIT pins at 500.
        let found = timed("search_activity", std::time::Duration::from_secs(2), || {
            db.search_activity("App12", 500).unwrap()
        });
        assert_eq!(found.len(), 500);

        // App detail: "App7" starts 247 times in the first 30 days and is
        // never idle (7 mod 4 = 3, so its rows alternate 3/1 mod 4).
        let app_sessions = timed(
            "get_app_sessions",
            std::time::Duration::from_secs(2),
            || {
                db.get_app_sessions("App7", anchor_ms, anchor_ms + 30 * day_ms)
                    .unwrap()
            },
        );
        assert_eq!(app_sessions.len(), 247);
    }

    #[test]
    fn fresh_database_seeds_the_default_categories() {
        let (_dir, db) = test_db();

        // Roadmap item 16 acceptance: a fresh database is seeded with the
        // sensible defaults, with fixed ids in order and their colours.
        let expected: Vec<Category> = [
            (1, "Work", "#3b82f6"),
            (2, "Meetings", "#8b5cf6"),
            (3, "Communication", "#06b6d4"),
            (4, "Learning", "#f59e0b"),
            (5, "Personal", "#10b981"),
            (6, "Other", "#6b7280"),
        ]
        .iter()
        .map(|(id, name, color)| Category {
            id: *id,
            name: (*name).to_string(),
            color: (*color).to_string(),
            // Item 18: the defaults carry no productivity judgement yet.
            productivity_level: "neutral".to_string(),
        })
        .collect();
        assert_eq!(db.list_categories().unwrap(), expected);
    }

    #[test]
    fn category_crud_with_colors_and_unique_names() {
        let (_dir, db) = test_db();

        // Create: the new category gets the next free id and reads back.
        let created = db
            .create_category("Research", "#ff00aa", "neutral")
            .unwrap();
        assert_eq!(created.id, 7);
        assert_eq!(created.name, "Research");
        assert_eq!(created.color, "#ff00aa");
        assert_eq!(created.productivity_level, "neutral");
        assert_eq!(db.list_categories().unwrap().len(), 7);

        // Update: the rename, recolour and new level are visible to readers.
        db.update_category(created.id, "Deep Work", "#00ff00", "productive")
            .unwrap();
        let updated: Vec<Category> = db
            .list_categories()
            .unwrap()
            .into_iter()
            .filter(|c| c.id == created.id)
            .collect();
        assert_eq!(
            updated,
            vec![Category {
                id: 7,
                name: "Deep Work".to_string(),
                color: "#00ff00".to_string(),
                productivity_level: "productive".to_string(),
            }]
        );

        // Uniqueness: a duplicate name is rejected by the pre-check with a
        // friendly error — never by the UNIQUE constraint, whose failure
        // would poison the connection — and the rejected writes changed
        // nothing.
        let dup = db
            .create_category("Work", "#123456", "neutral")
            .unwrap_err();
        assert!(
            dup.to_string().contains("already in use"),
            "unexpected error: {dup}"
        );
        let dup = db
            .update_category(7, "Work", "#123456", "neutral")
            .unwrap_err();
        assert!(
            dup.to_string().contains("already in use"),
            "unexpected error: {dup}"
        );

        // Reserved name: "Uncategorized" is the virtual bucket for
        // category-less rows (COALESCE fallback), so creating or renaming
        // onto it is rejected by the pre-check — a real category sharing
        // the name would merge with the bucket in every grouped query.
        let reserved = db
            .create_category("Uncategorized", "#65a30d", "neutral")
            .unwrap_err();
        assert!(
            reserved.to_string().contains("reserved"),
            "unexpected error: {reserved}"
        );
        let reserved = db
            .update_category(7, "Uncategorized", "#00ff00", "productive")
            .unwrap_err();
        assert!(
            reserved.to_string().contains("reserved"),
            "unexpected error: {reserved}"
        );
        assert_eq!(db.list_categories().unwrap().len(), 7);

        // Renaming a category to its own current name is not a conflict.
        db.update_category(7, "Deep Work", "#00ff00", "productive")
            .unwrap();

        // Missing id: update and delete fail with the error the command
        // layer maps to "Category {id} does not exist" — not silently no-op.
        let is_no_rows = |e: Box<dyn std::error::Error>| {
            e.downcast_ref::<duckdb::Error>()
                .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows))
        };
        assert!(is_no_rows(
            db.update_category(9999, "Ghost", "#000000", "neutral")
                .unwrap_err()
        ));
        assert!(is_no_rows(db.delete_category(9999).unwrap_err()));

        // Delete: only the targeted row goes; the defaults remain. This
        // statement follows the rejected duplicates above, so it also
        // proves the connection is not poisoned by pre-check rejections.
        db.delete_category(created.id).unwrap();
        let categories = db.list_categories().unwrap();
        assert_eq!(categories.len(), 6);
        assert!(categories.iter().all(|c| c.id <= 6));
    }

    /// Roadmap item 18, storage acceptance: the level is stored per category
    /// and readable through the commands, and every write path rejects an
    /// unknown level before touching the database.
    #[test]
    fn productivity_levels_are_validated_and_stored() {
        let (_dir, db) = test_db();

        // Create: a non-default level survives the round trip through the
        // stored row (list_categories reads the column back).
        let created = db
            .create_category("Deep Work", "#111111", "productive")
            .unwrap();
        assert_eq!(created.productivity_level, "productive");
        let listed: Vec<Category> = db
            .list_categories()
            .unwrap()
            .into_iter()
            .filter(|c| c.id == created.id)
            .collect();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].productivity_level, "productive");

        // Update: the new level is visible to readers too.
        db.update_category(created.id, "Deep Work", "#111111", "distracting")
            .unwrap();
        let listed: Vec<Category> = db
            .list_categories()
            .unwrap()
            .into_iter()
            .filter(|c| c.id == created.id)
            .collect();
        assert_eq!(listed[0].productivity_level, "distracting");

        // Validation: an unknown level is rejected with a friendly error
        // before any write — on create and on update, and case-sensitively
        // ("Productive" is not one of the three constants). The rejected
        // writes changed nothing.
        let bad = db
            .create_category("Bad", "#222222", "Productive")
            .unwrap_err();
        assert!(
            bad.to_string().contains("Invalid productivity level"),
            "unexpected error: {bad}"
        );
        let bad = db
            .update_category(created.id, "Deep Work", "#111111", "bogus")
            .unwrap_err();
        assert!(
            bad.to_string().contains("Invalid productivity level"),
            "unexpected error: {bad}"
        );
        let listed: Vec<Category> = db
            .list_categories()
            .unwrap()
            .into_iter()
            .filter(|c| c.id == created.id)
            .collect();
        assert_eq!(listed[0].productivity_level, "distracting");
        assert_eq!(db.list_categories().unwrap().len(), 7);

        // The connection stays usable after the rejections — the delete
        // below follows two failed writes.
        db.delete_category(created.id).unwrap();
        assert_eq!(db.list_categories().unwrap().len(), 6);
    }

    /// Roadmap item 18, migration acceptance: a v4-era database (rules and
    /// the link column present, categories without a level, bookkeeping
    /// 1–4) opens at the current schema with every existing category
    /// backfilled to 'neutral', and levels are writable right away.
    #[test]
    fn v4_database_is_upgraded_with_productivity_levels() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v4.duckdb");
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
                    is_audio_playing BOOLEAN,
                    category_id INTEGER
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:05:00',
                    'old title', 'C:\\Program Files\\OldApp\\old.exe', 'OldApp', false, false, 2
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categories (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    color TEXT NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO categories VALUES (2, 'Work', '#3b82f6')",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categorization_rules (
                    id INTEGER PRIMARY KEY,
                    priority INTEGER NOT NULL,
                    app_pattern TEXT NOT NULL,
                    process_pattern TEXT NOT NULL,
                    title_pattern TEXT NOT NULL,
                    category_id INTEGER NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            for version in 1..=4 {
                conn.execute(
                    &format!("INSERT INTO schema_meta VALUES ({version})"),
                    params![],
                )
                .unwrap();
            }
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);

        // The pre-existing data survived, and the backfill levelled the
        // column: 'neutral' is stored in the row, not just assumed on read.
        let categories = db.list_categories().unwrap();
        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].productivity_level, "neutral");
        let stored: String = db
            .conn
            .query_row(
                "SELECT productivity_level FROM categories WHERE id = 2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(stored, "neutral");

        // The v4 feature still works, and the new one is usable immediately:
        // a level can be written and read back without reopening.
        assert!(db.list_categorization_rules().unwrap().is_empty());
        db.update_category(2, "Work", "#3b82f6", "productive")
            .unwrap();
        assert_eq!(
            db.list_categories()
                .unwrap()
                .into_iter()
                .find(|c| c.id == 2)
                .unwrap()
                .productivity_level,
            "productive"
        );
    }

    #[test]
    fn deleted_default_categories_are_not_resurrected_on_reopen() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("categories.duckdb");
        {
            let db = Database::open(&path).unwrap();
            db.delete_category(1).unwrap(); // the "Work" default
        }

        // Re-open: the recorded version is already above v3, so migrate_v3
        // must not run again and re-seed the default the user deleted.
        let db = Database::open(&path).unwrap();
        let categories = db.list_categories().unwrap();
        assert_eq!(categories.len(), 5);
        assert!(categories.iter().all(|c| c.name != "Work"));
    }

    /// Roadmap item 17, migration acceptance: a v3-era database (activity
    /// rows, categories, bookkeeping 1–3) is upgraded through v4, v5, v6,
    /// v7, v8, v9 and v10 without any data loss, and the new features are
    /// usable right away.
    #[test]
    fn v3_database_is_upgraded_with_rules_and_link_column() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v3.duckdb");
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
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:05:00',
                    'old title', 'C:\\Program Files\\OldApp\\old.exe', 'OldApp', false, false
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
                "CREATE TABLE categories (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    color TEXT NOT NULL
                )",
                params![],
            )
            .unwrap();
            // One of the defaults migrate_v3 would have seeded at the time.
            conn.execute(
                "INSERT INTO categories VALUES (3, 'Learning', '#f59e0b')",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            for version in 1..=3 {
                conn.execute(
                    &format!("INSERT INTO schema_meta VALUES ({version})"),
                    params![],
                )
                .unwrap();
            }
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);

        // The pre-existing row survived and simply has no category.
        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.app_name, "OldApp");
        let category: Option<i64> = db
            .conn
            .query_row("SELECT category_id FROM activityRecords", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(category, None);

        // The v5 column was backfilled, and the v4 feature is usable on the
        // upgraded database.
        let categories = db.list_categories().unwrap();
        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].productivity_level, "neutral");
        assert!(db.list_categorization_rules().unwrap().is_empty());
        let rule = db
            .create_categorization_rule(1, "", "oldapp", "", 3)
            .unwrap();
        assert_eq!(rule.id, 1);
        assert_eq!(db.backfill_categorization().unwrap(), 1);
        let category: Option<i64> = db
            .conn
            .query_row("SELECT category_id FROM activityRecords", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(category, Some(3));
    }

    /// Roadmap item 19, migration acceptance: a v5-era database (entries
    /// with category_id, categorised categories, bookkeeping 1–5) is
    /// upgraded to v10 without data loss, every legacy entry gets a unique
    /// id, and projects and tags are usable right away.
    #[test]
    fn v5_database_is_upgraded_with_projects_and_tags() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v5.duckdb");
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
                    is_audio_playing BOOLEAN,
                    category_id INTEGER
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO activityRecords VALUES
                    ('2026-01-01 10:00:00', '2026-01-01 10:05:00',
                     'old title', 'C:\\Program Files\\OldApp\\old.exe', 'OldApp', false, false, NULL),
                    ('2026-01-02 10:00:00', '2026-01-02 10:05:00',
                     'newer title', 'C:\\Program Files\\NewApp\\new.exe', 'NewApp', true, false, 1)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categories (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    color TEXT NOT NULL,
                    productivity_level TEXT
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO categories VALUES
                    (1, 'Work', '#3b82f6', 'productive'),
                    (2, 'Personal', '#22c55e', 'neutral')",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categorization_rules (
                    id INTEGER PRIMARY KEY,
                    priority INTEGER NOT NULL,
                    app_pattern TEXT NOT NULL,
                    process_pattern TEXT NOT NULL,
                    title_pattern TEXT NOT NULL,
                    category_id INTEGER NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            for version in 1..=5 {
                conn.execute(
                    &format!("INSERT INTO schema_meta VALUES ({version})"),
                    params![],
                )
                .unwrap();
            }
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);

        // Both legacy rows survived with their data, and every one of them
        // got a unique id — no NULLs left behind.
        let entries = db.all_entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].app_name, "OldApp");
        assert_eq!(entries[1].app_name, "NewApp");
        let ids = db.all_entry_ids().unwrap();
        assert_eq!(ids.len(), 2);
        let unique: std::collections::HashSet<i64> = ids.iter().copied().collect();
        assert_eq!(unique.len(), 2, "backfilled ids must be unique");

        // The v5 data is intact.
        let categories = db.list_categories().unwrap();
        assert_eq!(categories.len(), 2);
        assert_eq!(categories[0].name, "Work");
        assert_eq!(categories[0].productivity_level, "productive");

        // The new features are usable on the upgraded database without a
        // reopen: links work on the backfilled ids right away.
        let project = db.create_project("Website").unwrap();
        let tag = db.create_tag("urgent").unwrap();
        db.set_entry_projects(ids[0], &[project.id]).unwrap();
        db.set_entry_tags(ids[1], &[tag.id]).unwrap();
        assert_eq!(db.list_entry_projects(ids[0]).unwrap(), vec![project]);
        assert_eq!(db.entries_for_tag(tag.id).unwrap().len(), 1);
        assert_eq!(db.list_entry_tags(ids[1]).unwrap(), vec![tag]);

        // A fresh insert continues the id sequence past the backfilled ones.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-03T10:00:00Z",
            "2026-01-03T10:05:00Z",
            false,
        ))
        .unwrap();
        let new_ids = db.all_entry_ids().unwrap();
        assert_eq!(new_ids.len(), 3);
        assert!(
            new_ids[2] > *ids.iter().max().unwrap(),
            "new ids must continue past the backfilled ones"
        );
    }

    /// Roadmap item 20, migration acceptance: a database frozen at v6 is
    /// upgraded in place — every v6 table is preserved with its data, the
    /// `manual` flag is added and defaults every pre-existing row to
    /// FALSE, and the new features (manual rows, edits, links) work on
    /// the upgraded database without a reopen. The fixture hand-builds
    /// the complete v6-era schema: only v7, v8, v9 and v10 run on a
    /// version-6 database, so every table the later code touches must
    /// already exist.
    #[test]
    fn v6_database_is_upgraded_with_the_manual_flag() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v6.duckdb");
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
                    is_audio_playing BOOLEAN,
                    category_id INTEGER,
                    id INTEGER
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO activityRecords VALUES
                    ('2026-01-01 10:00:00', '2026-01-01 10:05:00',
                     'old title', 'C:\\Program Files\\OldApp\\old.exe', 'OldApp', false, false, NULL, 1),
                    ('2026-01-02 10:00:00', '2026-01-02 10:05:00',
                     'newer title', 'C:\\Program Files\\NewApp\\new.exe', 'NewApp', true, false, NULL, 2)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE icons_entries (process_path TEXT PRIMARY KEY, icon_path TEXT)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categories (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    color TEXT NOT NULL,
                    productivity_level TEXT
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categorization_rules (
                    id INTEGER PRIMARY KEY,
                    priority INTEGER NOT NULL,
                    app_pattern TEXT NOT NULL,
                    process_pattern TEXT NOT NULL,
                    title_pattern TEXT NOT NULL,
                    category_id INTEGER NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE app_settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE projects (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE tags (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE
                )",
                params![],
            )
            .unwrap();
            for create in [
                "CREATE TABLE entry_projects (
                    entry_id INTEGER NOT NULL, project_id INTEGER NOT NULL
                )",
                "CREATE TABLE entry_tags (
                    entry_id INTEGER NOT NULL, tag_id INTEGER NOT NULL
                )",
                "CREATE TABLE category_projects (
                    category_id INTEGER NOT NULL, project_id INTEGER NOT NULL
                )",
                "CREATE TABLE category_tags (
                    category_id INTEGER NOT NULL, tag_id INTEGER NOT NULL
                )",
            ] {
                conn.execute(create, params![]).unwrap();
            }
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            for version in 1..=6 {
                conn.execute(
                    &format!("INSERT INTO schema_meta VALUES ({version})"),
                    params![],
                )
                .unwrap();
            }
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);

        // Both legacy rows survived untouched, and none of them is
        // flagged manual — they were all recorded by the collector.
        let entries = db.all_entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].app_name, "OldApp");
        assert_eq!(entries[1].app_name, "NewApp");
        let manual_rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM activityRecords WHERE manual IS TRUE",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(manual_rows, 0, "no pre-existing row may be flagged");

        // The new features work on the upgraded database without a reopen.
        let manual_id = db
            .insert_manual_entry(
                ts("2026-01-03T10:00:00Z"),
                ts("2026-01-03T10:30:00Z"),
                "typed in",
                "Code",
            )
            .unwrap();
        let tag = db.create_tag("manual").unwrap();
        db.set_entry_tags(manual_id, &[tag.id]).unwrap();
        assert_eq!(db.entries_for_tag(tag.id).unwrap().len(), 1);

        // A recorded row is editable too, with its data preserved.
        let rows = db
            .update_entry(
                2,
                ts("2026-01-02T10:00:00Z"),
                ts("2026-01-02T11:00:00Z"),
                "corrected title",
                "NewApp",
            )
            .unwrap();
        assert_eq!(rows, 1);
    }

    /// Roadmap item 19, CRUD acceptance: projects and tags are created
    /// with the next free id, listed in id order, renamed (their own name
    /// is never a conflict, another entity's name in the same table is),
    /// and deleted — in their own name spaces, and a missing id fails
    /// loudly instead of silently doing nothing.
    #[test]
    fn project_and_tag_crud() {
        let (_dir, db) = test_db();
        // A fresh database has no projects and no tags — unlike categories,
        // which come pre-seeded with six defaults.
        assert!(db.list_projects().unwrap().is_empty());
        assert!(db.list_tags().unwrap().is_empty());

        // Create: ids start at 1 in each table, independently.
        let project = db.create_project("Website").unwrap();
        assert_eq!(project.id, 1);
        let tag = db.create_tag("urgent").unwrap();
        assert_eq!(tag.id, 1);
        let second = db.create_tag("waiting").unwrap();
        assert_eq!(second.id, 2);
        let mobile = db.create_project("Mobile").unwrap();
        assert_eq!(mobile.id, 2);
        assert_eq!(
            db.list_projects().unwrap(),
            vec![project.clone(), mobile.clone()]
        );
        assert_eq!(db.list_tags().unwrap(), vec![tag.clone(), second.clone()]);

        // The name spaces are independent: a tag may carry the name a
        // project already uses, and vice versa.
        db.create_tag("Website").unwrap();
        db.create_project("urgent").unwrap();

        // Update: renames stick; renaming to the entity's own current name
        // is not a conflict; another entity's name in the same table is.
        db.update_project(project.id, "Website v2").unwrap();
        db.update_project(project.id, "Website v2").unwrap();
        db.update_tag(tag.id, "urgent!").unwrap();
        let taken = db.update_tag(second.id, "urgent!").unwrap_err();
        assert!(
            taken.to_string().contains("already in use"),
            "unexpected error: {taken}"
        );
        let dup = db.create_project("Mobile").unwrap_err();
        assert!(
            dup.to_string().contains("already in use"),
            "unexpected error: {dup}"
        );

        // Missing ids fail loudly instead of silently doing nothing.
        let is_no_rows = |e: Box<dyn std::error::Error>| {
            e.downcast_ref::<duckdb::Error>()
                .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows))
        };
        assert!(is_no_rows(db.update_project(9999, "Ghost").unwrap_err()));
        assert!(is_no_rows(db.delete_project(9999).unwrap_err()));
        assert!(is_no_rows(db.update_tag(9999, "Ghost").unwrap_err()));
        assert!(is_no_rows(db.delete_tag(9999).unwrap_err()));
        assert!(matches!(
            db.list_entry_projects(9999).unwrap_err(),
            duckdb::Error::QueryReturnedNoRows
        ));
        assert!(matches!(
            db.list_category_tags(9999).unwrap_err(),
            duckdb::Error::QueryReturnedNoRows
        ));

        // Delete: the entity goes, in its own table only.
        db.delete_project(project.id).unwrap();
        db.delete_tag(tag.id).unwrap();
        let projects = db.list_projects().unwrap();
        assert_eq!(projects.len(), 2);
        assert_eq!(projects[0], mobile);
        assert_eq!(projects[1].name, "urgent");
        let tags = db.list_tags().unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].name, "waiting");
        assert_eq!(tags[1].name, "Website");
    }

    /// Roadmap item 19, linking acceptance: entries and categories both
    /// link many-to-many to projects and tags. Setting links replaces the
    /// full set (duplicates in the input ignored); an unknown target fails
    /// friendly and leaves the old links untouched; deleting a project or
    /// tag removes exactly its links and nothing else.
    #[test]
    fn links_are_many_to_many_and_replace_as_a_full_set() {
        let (_dir, db) = test_db();
        let p1 = db.create_project("Alpha").unwrap();
        let p2 = db.create_project("Beta").unwrap();
        let t1 = db.create_tag("red").unwrap();
        let t2 = db.create_tag("blue").unwrap();

        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-02T10:00:00Z",
            "2026-01-02T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-03T10:00:00Z",
            "2026-01-03T10:05:00Z",
            false,
        ))
        .unwrap();
        let ids = db.all_entry_ids().unwrap();
        assert_eq!(ids.len(), 3);

        // Several links at once; duplicates in the input are ignored, and
        // the read-back is in id order.
        db.set_entry_projects(ids[0], &[p2.id, p1.id, p1.id])
            .unwrap();
        db.set_entry_tags(ids[0], &[t1.id, t2.id]).unwrap();
        assert_eq!(
            db.list_entry_projects(ids[0]).unwrap(),
            vec![p1.clone(), p2.clone()]
        );
        assert_eq!(
            db.list_entry_tags(ids[0]).unwrap(),
            vec![t1.clone(), t2.clone()]
        );

        // Many-to-many in both directions: the same tag lands on several
        // entries, and entries_for_tag sees exactly them, oldest first.
        db.set_entry_tags(ids[1], &[t1.id]).unwrap();
        db.set_entry_tags(ids[2], &[t1.id]).unwrap();
        let tagged = db.entries_for_tag(t1.id).unwrap();
        assert_eq!(tagged.len(), 3);
        assert_eq!(tagged[0].app_name, "Code");
        assert_eq!(tagged[1].app_name, "Firefox");
        assert_eq!(tagged[2].app_name, "Code");

        // Full-set replacement: the old links are gone, the new ones are
        // in; an empty set clears the owner's links.
        db.set_entry_tags(ids[0], &[t2.id]).unwrap();
        assert_eq!(db.list_entry_tags(ids[0]).unwrap(), vec![t2.clone()]);
        db.set_entry_projects(ids[0], &[]).unwrap();
        assert!(db.list_entry_projects(ids[0]).unwrap().is_empty());

        // Categories link the same way.
        let category = db.list_categories().unwrap()[0].id;
        db.set_category_projects(category, &[p1.id]).unwrap();
        db.set_category_tags(category, &[t2.id]).unwrap();
        assert_eq!(
            db.list_category_projects(category).unwrap(),
            vec![p1.clone()]
        );
        assert_eq!(db.list_category_tags(category).unwrap(), vec![t2.clone()]);

        // Unknown targets fail friendly — with the full message — and
        // leave the owner's existing links intact (the pre-check runs
        // before any write, so the connection is never poisoned either).
        let err = db.set_entry_tags(ids[1], &[t1.id, 9999]).unwrap_err();
        assert!(
            err.to_string().contains("tags id 9999 does not exist"),
            "unexpected error: {err}"
        );
        assert_eq!(db.list_entry_tags(ids[1]).unwrap(), vec![t1.clone()]);
        let err = db.set_category_projects(category, &[9999]).unwrap_err();
        assert!(
            err.to_string().contains("projects id 9999 does not exist"),
            "unexpected error: {err}"
        );
        assert_eq!(
            db.list_category_projects(category).unwrap(),
            vec![p1.clone()]
        );

        // Unknown owners fail with the no-rows error the command layer
        // maps to "{Entity} {id} does not exist".
        assert!(db.set_entry_projects(9999, &[p1.id]).is_err());
        assert!(db.set_entry_tags(9999, &[t1.id]).is_err());
        assert!(db.set_category_projects(9999, &[p1.id]).is_err());
        assert!(db.set_category_tags(9999, &[t1.id]).is_err());
        // Reading links for a missing owner fails the same way.
        assert!(matches!(
            db.list_entry_projects(9999).unwrap_err(),
            duckdb::Error::QueryReturnedNoRows
        ));
        assert!(matches!(
            db.list_category_tags(9999).unwrap_err(),
            duckdb::Error::QueryReturnedNoRows
        ));

        // Deleting a project removes exactly its links: the category's
        // project link goes, entries and the other entities survive.
        db.delete_project(p1.id).unwrap();
        assert!(db.list_category_projects(category).unwrap().is_empty());
        // Raw counts as well: the getters above filter against live
        // entities and would hide a dangling row, and a dangling
        // `category_projects` row is not cosmetic — see the id-reuse
        // check at the end of this test.
        assert_eq!(category_link_rows(&db, category), (0, 1));
        assert_eq!(db.list_projects().unwrap(), vec![p2.clone()]);
        assert_eq!(db.all_entries().unwrap().len(), 3);
        assert_eq!(db.list_categories().unwrap().len(), 6);

        // Deleting a tag removes exactly its links, on entries and
        // categories alike — and never touches the other tag's links.
        db.delete_tag(t2.id).unwrap();
        assert!(db.list_entry_tags(ids[0]).unwrap().is_empty());
        assert!(db.list_category_tags(category).unwrap().is_empty());
        // ids[0] carried t2 only (its project links were cleared above),
        // the category carried t2 only.
        assert_eq!(entry_link_rows(&db, ids[0]), (0, 0));
        assert_eq!(category_link_rows(&db, category), (0, 0));
        assert_eq!(db.entries_for_tag(t1.id).unwrap().len(), 2); // ids[1], ids[2]
        assert_eq!(db.list_tags().unwrap(), vec![t1.clone()]);
        assert_eq!(db.list_entry_tags(ids[1]).unwrap(), vec![t1]);

        // Why the raw counts matter: entity ids are reused via
        // `MAX(id)+1` once a table empties. A dangling `category_projects`
        // row left by `delete_project` would silently re-link the category
        // to the next project that inherits the old id — and the
        // live-filtered getter would happily show it.
        db.delete_project(p2.id).unwrap();
        assert!(db.list_projects().unwrap().is_empty());
        let p3 = db.create_project("Gamma").unwrap();
        assert_eq!(p3.id, p1.id, "the emptied table reuses the old id");
        assert!(db.list_category_projects(category).unwrap().is_empty());
        assert_eq!(category_link_rows(&db, category), (0, 0));
    }

    /// Roadmap item 19, acceptance criterion: "filtering by tag works" —
    /// exactly the linked entries come back, oldest first; a tag nobody
    /// carries matches nothing.
    #[test]
    fn filtering_by_tag_returns_linked_entries() {
        let (_dir, db) = test_db();
        let invoices = db.create_tag("invoices").unwrap();
        let fyi = db.create_tag("fyi").unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-02T10:00:00Z",
            "2026-01-02T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-03T10:00:00Z",
            "2026-01-03T10:05:00Z",
            false,
        ))
        .unwrap();
        let ids = db.all_entry_ids().unwrap();

        db.set_entry_tags(ids[1], &[invoices.id]).unwrap();
        db.set_entry_tags(ids[2], &[fyi.id]).unwrap();

        let filtered = db.entries_for_tag(invoices.id).unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].app_name, "Firefox");
        assert_eq!(filtered[0].start_time, ts("2026-01-02T10:00:00Z"));

        // Oldest first when several entries carry the tag (Jan 3 carries
        // "fyi", not "invoices").
        db.set_entry_tags(ids[0], &[invoices.id]).unwrap();
        let filtered = db.entries_for_tag(invoices.id).unwrap();
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].start_time, ts("2026-01-01T10:00:00Z"));
        assert_eq!(filtered[1].start_time, ts("2026-01-02T10:00:00Z"));

        // A tag nobody carries matches nothing.
        let lonely = db.create_tag("lonely").unwrap();
        assert!(db.entries_for_tag(lonely.id).unwrap().is_empty());
    }

    /// Entry ids are unique among live entries. After a delete-all the
    /// sequence restarts at MAX(id) + 1 over the remaining rows, so a
    /// deleted id can come back — safe, because every deletion path
    /// removes link rows before the entries, so no links are left for a
    /// recycled id to inherit.
    #[test]
    fn entry_id_reuse_after_delete_all_inherits_no_links() {
        let (_dir, db) = test_db();
        let project = db.create_project("Alpha").unwrap();
        let tag = db.create_tag("red").unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-02T10:00:00Z",
            "2026-01-02T10:05:00Z",
            false,
        ))
        .unwrap();
        assert_eq!(db.all_entry_ids().unwrap(), vec![1, 2]);
        db.set_entry_tags(1, &[tag.id]).unwrap();
        db.set_entry_projects(2, &[project.id]).unwrap();

        // Delete-all: the entries go and their link rows go with them
        // (links first), so nothing can outlive its entry.
        db.delete_all_entries().unwrap();
        assert!(db.all_entry_ids().unwrap().is_empty());
        assert_eq!(entry_link_rows(&db, 1), (0, 0));
        assert_eq!(entry_link_rows(&db, 2), (0, 0));

        // The sequence restarts — id 1 is back — and starts with empty
        // links: nothing is inherited from the old entry.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-03T10:00:00Z",
            "2026-01-03T10:05:00Z",
            false,
        ))
        .unwrap();
        assert_eq!(db.all_entry_ids().unwrap(), vec![1]);
        assert_eq!(entry_link_rows(&db, 1), (0, 0));
        assert!(db.list_entry_tags(1).unwrap().is_empty());
        assert!(db.list_entry_projects(1).unwrap().is_empty());
        assert!(db.entries_for_tag(tag.id).unwrap().is_empty());
    }

    /// Counts the entry-side link rows for one entry id, raw — the public
    /// API cannot see the links of entries that no longer exist, and that
    /// is exactly what the deletion paths must clean up.
    fn entry_link_rows(db: &Database, entry_id: i64) -> (i64, i64) {
        let projects: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM entry_projects WHERE entry_id = ?1",
                params![entry_id],
                |row| row.get(0),
            )
            .unwrap();
        let tags: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM entry_tags WHERE entry_id = ?1",
                params![entry_id],
                |row| row.get(0),
            )
            .unwrap();
        (projects, tags)
    }

    /// Counts the category-side link rows for one category id, raw — the
    /// live-filtered getters hide rows pointing at a deleted category, and
    /// a dangling row plus an id reused by `MAX(id)+1` would silently
    /// re-link a brand-new entity to it.
    fn category_link_rows(db: &Database, category_id: i64) -> (i64, i64) {
        let projects: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM category_projects WHERE category_id = ?1",
                params![category_id],
                |row| row.get(0),
            )
            .unwrap();
        let tags: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM category_tags WHERE category_id = ?1",
                params![category_id],
                |row| row.get(0),
            )
            .unwrap();
        (projects, tags)
    }

    /// Roadmap item 19, deletion acceptance: every path that removes
    /// entries also removes their links — and only their links. Projects
    /// and tags themselves survive; surviving entries keep theirs.
    #[test]
    fn entry_deletion_paths_clean_up_links() {
        let (_dir, db) = test_db();
        let project = db.create_project("Alpha").unwrap();
        let tag = db.create_tag("red").unwrap();

        // Four entries: two apps across four days.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-02T10:00:00Z",
            "2026-01-02T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-03T10:00:00Z",
            "2026-01-03T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-04T10:00:00Z",
            "2026-01-04T10:05:00Z",
            false,
        ))
        .unwrap();
        let ids = db.all_entry_ids().unwrap();
        assert_eq!(ids, vec![1, 2, 3, 4]);
        // E1 -> project+tag, E2 -> tag, E3 -> project, E4 -> project+tag.
        db.set_entry_projects(ids[0], &[project.id]).unwrap();
        db.set_entry_tags(ids[0], &[tag.id]).unwrap();
        db.set_entry_tags(ids[1], &[tag.id]).unwrap();
        db.set_entry_projects(ids[2], &[project.id]).unwrap();
        db.set_entry_projects(ids[3], &[project.id]).unwrap();
        db.set_entry_tags(ids[3], &[tag.id]).unwrap();

        // App deletion: only the Firefox entries lose their links.
        assert_eq!(db.delete_entries_for_app("Firefox").unwrap(), 2);
        assert_eq!(entry_link_rows(&db, ids[1]), (0, 0));
        assert_eq!(entry_link_rows(&db, ids[3]), (0, 0));
        assert_eq!(entry_link_rows(&db, ids[0]), (1, 1));
        assert_eq!(entry_link_rows(&db, ids[2]), (1, 0));
        assert_eq!(db.entries_for_tag(tag.id).unwrap().len(), 1); // only E1; E3 carries the project, not the tag

        // Range deletion: only the Jan 1 entry loses its links.
        let start = epoch_ms("2026-01-01T00:00:00Z");
        let end = epoch_ms("2026-01-02T00:00:00Z");
        assert_eq!(db.delete_entries_between(start, end).unwrap(), 1);
        assert_eq!(entry_link_rows(&db, ids[0]), (0, 0));
        assert_eq!(entry_link_rows(&db, ids[2]), (1, 0));

        // Purge: entries ending before the cutoff lose theirs.
        let purged = db
            .purge_entries_older_than(ts("2026-01-04T00:00:00Z"))
            .unwrap();
        assert_eq!(purged, 1); // E3; E4 already went with the app deletion
        assert_eq!(entry_link_rows(&db, ids[2]), (0, 0));
        assert!(db.entries_for_tag(tag.id).unwrap().is_empty());

        // Delete-all: the last entry goes and every entry-side link row
        // with it.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-02-01T10:00:00Z",
            "2026-02-01T10:05:00Z",
            false,
        ))
        .unwrap();
        let fresh = db.all_entry_ids().unwrap();
        // The sequence restarts at MAX(id) + 1 over the (now empty) table:
        // id 1 is back — safe, because E1's links died with E1.
        assert_eq!(fresh, vec![1]);
        db.set_entry_projects(fresh[0], &[project.id]).unwrap();
        db.set_entry_tags(fresh[0], &[tag.id]).unwrap();
        assert_eq!(db.delete_all_entries().unwrap(), 1);
        assert_eq!(entry_link_rows(&db, fresh[0]), (0, 0));
        assert!(db.all_entry_ids().unwrap().is_empty());

        // The entities themselves survived every deletion path.
        assert_eq!(db.list_projects().unwrap(), vec![project]);
        assert_eq!(db.list_tags().unwrap(), vec![tag]);
    }

    /// Roadmap item 17, insert-path acceptance: entries are categorized the
    /// moment they are stored — the collector's and the JSON import's
    /// single chokepoint.
    #[test]
    fn new_entries_are_categorized_on_insert() {
        let (_dir, db) = test_db();
        db.create_categorization_rule(1, "code", "", "", 1).unwrap();

        // The entry() helper builds app "Code", title "Code title" and
        // process "C:\Program Files\Code\Code.exe" — the app rule matches.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        // Nothing matches this one.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            false,
        ))
        .unwrap();

        let categories: Vec<Option<i64>> = db
            .conn
            .prepare("SELECT category_id FROM activityRecords ORDER BY start_time")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(categories, vec![Some(1), None]);
    }

    /// Roadmap item 17, backfill acceptance: rules apply to rows that
    /// already exist, the result agrees with the pure matcher, a second run
    /// changes nothing, and unmatched rows keep their current category.
    #[test]
    fn backfill_applies_rules_to_existing_rows() {
        let (_dir, db) = test_db();

        // Three entries inserted while no rules exist — all uncategorized.
        for (app, hour) in [("Code", 10), ("Spotify", 11), ("Firefox", 12)] {
            db.insert_activity_entry(&entry(
                app,
                &format!("2026-01-01T{hour:02}:00:00Z"),
                &format!("2026-01-01T{hour:02}:05:00Z"),
                false,
            ))
            .unwrap();
        }
        assert_eq!(
            db.backfill_categorization().unwrap(),
            0,
            "no rules: nothing changes"
        );

        // Rules: for "Code" the title rule wins by priority; the app rule
        // catches "Spotify"; nothing matches "Firefox".
        db.create_categorization_rule(2, "code", "", "", 1).unwrap(); // id 1
        db.create_categorization_rule(1, "", "", "code", 2).unwrap(); // id 2
        db.create_categorization_rule(1, "", "spotify", "", 4)
            .unwrap(); // id 3
        db.create_categorization_rule(9, "nothing here", "", "", 3)
            .unwrap(); // id 4
                       // Same priority as id 2 and also matching "Code": the tie must go to
                       // the lower id in the SQL mirror too, not just in `select_category`.
        db.create_categorization_rule(1, "code", "", "", 5).unwrap(); // id 5

        assert_eq!(db.backfill_categorization().unwrap(), 2);

        // Agreement with the pure matcher on the very same fixture: the
        // set-based CASE and `select_category` cannot drift apart.
        let rules = db.list_categorization_rules().unwrap();
        let rows: Vec<(String, String, String, Option<i64>)> = db
            .conn
            .prepare(
                "SELECT app_name, process_path, title, category_id
                 FROM activityRecords ORDER BY start_time",
            )
            .unwrap()
            .query_map([], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        for (app, process, title, category_id) in &rows {
            assert_eq!(
                category_id,
                &crate::core::categorize::select_category(&rules, app, process, title),
                "backfill and the pure matcher disagree on {app}"
            );
        }
        // Sanity: the expected winner for "Code" is rule 2 — priority 1
        // beats id 1's priority 2, and id 2 beats id 5 on the tie-break.
        let code = rows.iter().find(|(app, ..)| app == "Code").unwrap();
        assert_eq!(code.3, Some(2));

        // Idempotent: a second run changes nothing.
        assert_eq!(db.backfill_categorization().unwrap(), 0);

        // Unmatched rows keep whatever category they already had.
        db.conn
            .execute(
                "UPDATE activityRecords SET category_id = 6 WHERE app_name = 'Firefox'",
                params![],
            )
            .unwrap();
        assert_eq!(db.backfill_categorization().unwrap(), 0);
        let firefox: Option<i64> = db
            .conn
            .query_row(
                "SELECT category_id FROM activityRecords WHERE app_name = 'Firefox'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(firefox, Some(6));
    }

    /// LIKE metacharacters in a pattern are matched **literally**, SQL
    /// quotes are harmless bound parameters, and the statement text stays
    /// intact (only fixed column names are interpolated).
    #[test]
    fn backfill_matches_like_metacharacters_literally() {
        let (_dir, db) = test_db();
        db.create_categorization_rule(1, "", "", "50%_off! 'quoted'", 3)
            .unwrap();

        // Matches: the title contains the pattern's characters verbatim
        // (case-insensitively).
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 10:00:00', '2026-01-01 10:05:00',
                    'SALE 50%_OFF! ''QUOTED'' TODAY', 'C:\\x\\a.exe', 'App', false, false, NULL, 1, false
                )",
                params![],
            )
            .unwrap();
        // Does not match: without the literal '%' and '_' the substring is
        // not there — an unescaped pattern would have wild-matched this.
        db.conn
            .execute(
                "INSERT INTO activityRecords VALUES (
                    '2026-01-01 11:00:00', '2026-01-01 11:05:00',
                    'SALE 50XOFF! ''QUOTED'' TODAY', 'C:\\x\\a.exe', 'App', false, false, NULL, 2, false
                )",
                params![],
            )
            .unwrap();

        assert_eq!(db.backfill_categorization().unwrap(), 1);
        let categories: Vec<Option<i64>> = db
            .conn
            .prepare("SELECT category_id FROM activityRecords ORDER BY start_time")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(categories, vec![Some(3), None]);

        // The injection-shaped pattern was stored and matched as literal
        // text; the table itself is untouched.
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM activityRecords", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 2);
        let rules = db.list_categorization_rules().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].title_pattern, "50%_off! 'quoted'");
    }

    /// Deleting a category never deletes recorded time: the entries survive
    /// and simply lose the link, the rules routing to it go with it, and
    /// neither a new insert nor a re-backfill can resurrect the dangling id.
    #[test]
    fn deleting_a_category_clears_entries_and_their_rules() {
        let (_dir, db) = test_db();
        let category = db
            .create_category("Research", "#ff00aa", "neutral")
            .unwrap(); // id 7
        db.create_categorization_rule(1, "code", "", "", category.id)
            .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T10:00:00Z",
            "2026-01-01T10:05:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-01T11:00:00Z",
            "2026-01-01T11:05:00Z",
            false,
        ))
        .unwrap();

        // Roadmap item 19: the category's project and tag links die with
        // it. The raw counts prove the cleanup — the live-filtered getters
        // cannot see rows pointing at a deleted category, and a dangling
        // row would re-surface the moment an id is reused.
        let project = db.create_project("Archive").unwrap();
        let tag = db.create_tag("old").unwrap();
        db.set_category_projects(category.id, &[project.id])
            .unwrap();
        db.set_category_tags(category.id, &[tag.id]).unwrap();
        assert_eq!(category_link_rows(&db, category.id), (1, 1));

        db.delete_category(category.id).unwrap();

        assert_eq!(
            category_link_rows(&db, category.id),
            (0, 0),
            "project and tag links must go with the category"
        );
        assert_eq!(
            db.list_projects().unwrap().len(),
            1,
            "the project entity itself survives"
        );
        assert_eq!(
            db.list_tags().unwrap().len(),
            1,
            "the tag entity itself survives"
        );
        assert!(
            db.list_categorization_rules().unwrap().is_empty(),
            "rules routing to a deleted category must go with it"
        );
        let categories: Vec<Option<i64>> = db
            .conn
            .prepare("SELECT category_id FROM activityRecords ORDER BY start_time")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(categories, vec![None, None]);
        assert_eq!(db.all_entries().unwrap().len(), 2, "entries must survive");

        // A re-backfill and a new "Code" insert must not re-assign the
        // dangling id 7 — the rule is gone, so nothing matches any more.
        assert_eq!(db.backfill_categorization().unwrap(), 0);
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-01T12:00:00Z",
            "2026-01-01T12:05:00Z",
            false,
        ))
        .unwrap();
        let categories: Vec<Option<i64>> = db
            .conn
            .prepare("SELECT category_id FROM activityRecords ORDER BY start_time")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(categories, vec![None, None, None]);
    }

    /// Rule CRUD, ordering and validation: sequential ids, (priority, id)
    /// list order, friendly errors for blank rules and unknown categories,
    /// QueryReturnedNoRows for missing ids — and a connection that stays
    /// usable after every rejected write.
    #[test]
    fn rule_crud_validation_and_errors() {
        let (_dir, db) = test_db();

        // Create: sequential ids, fields round-trip.
        let first = db.create_categorization_rule(5, "code", "", "", 1).unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(first.priority, 5);
        let second = db
            .create_categorization_rule(1, "", "firefox", "", 2)
            .unwrap();
        assert_eq!(second.id, 2);
        // The list is ordered by (priority, id): rule 2 (priority 1) first.
        let listed = db.list_categorization_rules().unwrap();
        assert_eq!(listed.iter().map(|r| r.id).collect::<Vec<_>>(), vec![2, 1]);

        // Update: the changes are visible to readers.
        db.update_categorization_rule(1, 3, "visual studio code", "", "", 4)
            .unwrap();
        let updated = db
            .list_categorization_rules()
            .unwrap()
            .into_iter()
            .find(|r| r.id == 1)
            .unwrap();
        assert_eq!(updated.priority, 3);
        assert_eq!(updated.app_pattern, "visual studio code");
        assert_eq!(updated.category_id, 4);

        // Validation: all-blank patterns and unknown categories are
        // rejected with friendly errors.
        let blank = db
            .create_categorization_rule(1, "  ", "", "\t", 1)
            .unwrap_err();
        assert!(
            blank.to_string().contains("at least one non-empty pattern"),
            "unexpected error: {blank}"
        );
        let missing = db
            .create_categorization_rule(1, "code", "", "", 999)
            .unwrap_err();
        assert!(
            missing.to_string().contains("Category 999 does not exist"),
            "unexpected error: {missing}"
        );
        let blank_update = db
            .update_categorization_rule(1, 1, "", "", "", 1)
            .unwrap_err();
        assert!(
            blank_update
                .to_string()
                .contains("at least one non-empty pattern"),
            "unexpected error: {blank_update}"
        );
        // The rejected writes changed nothing…
        assert_eq!(db.list_categorization_rules().unwrap().len(), 2);

        // Missing id: update and delete fail with QueryReturnedNoRows —
        // which the command layer maps to "Rule {id} does not exist".
        let is_no_rows = |e: Box<dyn std::error::Error>| {
            e.downcast_ref::<duckdb::Error>()
                .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows))
        };
        assert!(is_no_rows(
            db.update_categorization_rule(9999, 1, "a", "", "", 1)
                .unwrap_err()
        ));
        assert!(is_no_rows(db.delete_categorization_rule(9999).unwrap_err()));

        // Delete: only the targeted rule goes — and every statement above
        // proves the connection survived the rejected writes unpoisoned.
        db.delete_categorization_rule(2).unwrap();
        let listed = db.list_categorization_rules().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, 1);
    }

    // ---- Goals (roadmap item 32) ----

    /// Goal CRUD, ordering, validation and duplicates: sequential ids,
    /// id-ordered list, the scope value trimmed and canonicalized on the
    /// way in, friendly errors for bad enums, non-positive targets,
    /// malformed app and category scopes, a rejected duplicate create
    /// **and** an update colliding with another goal, QueryReturnedNoRows
    /// for missing ids — and a connection that stays usable after every
    /// rejected write.
    #[test]
    fn goal_crud_validation_and_errors() {
        let (_dir, db) = test_db();

        // Create: sequential ids, fields round-trip, the scope value is
        // trimmed.
        let first = db.create_goal("min", "app", "Firefox", "day", 120).unwrap();
        assert_eq!(first.id, 1);
        assert_eq!(first.kind, "min");
        assert_eq!(first.scope_type, "app");
        assert_eq!(first.scope_value, "Firefox");
        assert_eq!(first.period, "day");
        assert_eq!(first.target_minutes, 120);
        let second = db.create_goal("max", "category", "2", "week", 600).unwrap();
        assert_eq!(second.id, 2);
        let third = db.create_goal("min", "app", " Code ", "week", 300).unwrap();
        assert_eq!(third.scope_value, "Code", "the scope value is trimmed");
        let listed = db.list_goals().unwrap();
        assert_eq!(
            listed.iter().map(|g| g.id).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );

        // Update: the changes are visible to readers, and updating in
        // place (keeping one's own shape) is not a duplicate of oneself.
        db.update_goal(1, "max", "app", "Firefox", "day", 90)
            .unwrap();
        let updated = db
            .list_goals()
            .unwrap()
            .into_iter()
            .find(|g| g.id == 1)
            .unwrap();
        assert_eq!(updated.kind, "max");
        assert_eq!(updated.target_minutes, 90);
        db.update_goal(2, "max", "category", "2", "week", 600)
            .unwrap();

        // Validation: every enum is checked against its constant list, the
        // target must be positive, app scopes need a name and category
        // scopes need an existing category.
        let bad_kind = db
            .create_goal("around", "app", "Firefox", "day", 60)
            .unwrap_err();
        assert!(
            bad_kind.to_string().contains("expected min or max"),
            "unexpected error: {bad_kind}"
        );
        let bad_period = db
            .create_goal("min", "app", "Firefox", "month", 60)
            .unwrap_err();
        assert!(
            bad_period.to_string().contains("expected day or week"),
            "unexpected error: {bad_period}"
        );
        let bad_scope = db
            .create_goal("min", "user", "Firefox", "day", 60)
            .unwrap_err();
        assert!(
            bad_scope.to_string().contains("expected app or category"),
            "unexpected error: {bad_scope}"
        );
        let zero_target = db
            .create_goal("min", "app", "Firefox", "day", 0)
            .unwrap_err();
        assert!(
            zero_target
                .to_string()
                .contains("positive number of minutes"),
            "unexpected error: {zero_target}"
        );
        let negative_target = db
            .create_goal("min", "app", "Firefox", "day", -30)
            .unwrap_err();
        assert!(
            negative_target
                .to_string()
                .contains("positive number of minutes"),
            "unexpected error: {negative_target}"
        );
        let blank_app = db.create_goal("min", "app", "   ", "day", 60).unwrap_err();
        assert!(
            blank_app.to_string().contains("non-empty app name"),
            "unexpected error: {blank_app}"
        );
        let non_numeric = db
            .create_goal("min", "category", "Work", "day", 60)
            .unwrap_err();
        assert!(
            non_numeric.to_string().contains("expected a category id"),
            "unexpected error: {non_numeric}"
        );
        let missing_category = db
            .create_goal("min", "category", "999", "day", 60)
            .unwrap_err();
        assert!(
            missing_category
                .to_string()
                .contains("Category 999 does not exist"),
            "unexpected error: {missing_category}"
        );
        // The same validation runs on update:
        let bad_update = db.update_goal(1, "min", "app", "", "day", 60).unwrap_err();
        assert!(
            bad_update.to_string().contains("non-empty app name"),
            "unexpected error: {bad_update}"
        );

        // Duplicates: the same (kind, scope_type, scope_value, period) is
        // rejected with a friendly error naming the scope — after trimming,
        // so surrounding whitespace cannot sneak a second goal past the
        // check. A different period, kind or scope is a different goal.
        let dup = db
            .create_goal("max", "app", "  Firefox  ", "day", 45)
            .unwrap_err();
        assert!(
            dup.to_string()
                .contains("max day goal for app \"Firefox\" already exists"),
            "unexpected error: {dup}"
        );
        let dup_category = db
            .create_goal("max", "category", "2", "week", 1)
            .unwrap_err();
        assert!(
            dup_category
                .to_string()
                .contains("max week goal for category 2 already exists"),
            "unexpected error: {dup_category}"
        );
        // A different period is allowed…
        let week_goal = db.create_goal("max", "app", "Firefox", "week", 45).unwrap();
        assert_eq!(week_goal.id, 4);
        // …but an update colliding with another goal is rejected:
        let collide = db
            .update_goal(3, "max", "app", "Firefox", "week", 60)
            .unwrap_err();
        assert!(
            collide
                .to_string()
                .contains("max week goal for app \"Firefox\" already exists"),
            "unexpected error: {collide}"
        );
        // The rejected writes changed nothing…
        assert_eq!(db.list_goals().unwrap().len(), 4);

        // Category scope is canonicalized before it is stored: " +2 " trims
        // *and* re-renders to "2" (Rust's parser accepts both spellings),
        // so padded ids cannot sneak past the duplicate pre-check — which
        // compares strings — or survive the delete_category cleanup, which
        // deletes by the canonical id.
        let padded = db
            .create_goal("min", "category", " +2 ", "day", 60)
            .unwrap();
        assert_eq!(padded.id, 5);
        assert_eq!(padded.scope_value, "2");
        let dup_padded = db
            .create_goal("min", "category", "002", "day", 75)
            .unwrap_err();
        assert!(
            dup_padded
                .to_string()
                .contains("min day goal for category 2 already exists"),
            "unexpected error: {dup_padded}"
        );
        db.delete_goal(padded.id).unwrap();
        assert_eq!(db.list_goals().unwrap().len(), 4);

        // Missing id: update and delete fail with QueryReturnedNoRows —
        // which the command layer maps to "Goal {id} does not exist".
        let is_no_rows = |e: Box<dyn std::error::Error>| {
            e.downcast_ref::<duckdb::Error>()
                .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows))
        };
        assert!(is_no_rows(
            db.update_goal(9999, "min", "app", "X", "day", 60)
                .unwrap_err()
        ));
        assert!(is_no_rows(db.delete_goal(9999).unwrap_err()));

        // Delete: only the targeted goal goes — and every statement above
        // proves the connection survived the rejected writes unpoisoned.
        db.delete_goal(2).unwrap();
        let listed = db.list_goals().unwrap();
        assert_eq!(
            listed.iter().map(|g| g.id).collect::<Vec<_>>(),
            vec![1, 3, 4]
        );
    }

    /// Roadmap item 32 meets item 16's discipline: deleting a category
    /// takes its goals with it — a dangling goal would silently start
    /// counting time for whichever category later reuses the id — while
    /// app goals and recorded time are untouched.
    #[test]
    fn deleting_a_category_removes_its_goals_only() {
        let (_dir, db) = test_db();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-05T09:00:00Z",
            "2026-01-05T10:00:00Z",
            false,
        ))
        .unwrap();
        // Category 2 is one of the v3-seeded defaults ("Meetings").
        db.create_goal("min", "category", "2", "day", 60).unwrap();
        db.create_goal("max", "category", "2", "week", 600).unwrap();
        db.create_goal("min", "app", "Firefox", "day", 120).unwrap();
        // A goal on a *different* category must survive the cleanup too —
        // otherwise "removes its goals" could pass by removing everything.
        db.create_goal("min", "category", "3", "day", 45).unwrap();

        db.delete_category(2).unwrap();

        let goals = db.list_goals().unwrap();
        assert_eq!(
            goals
                .iter()
                .map(|g| (g.id, g.scope_type.as_str(), g.scope_value.as_str()))
                .collect::<Vec<_>>(),
            vec![(3, "app", "Firefox"), (4, "category", "3")],
            "category 2's goals died with it; the app goal and category 3's goal survived"
        );
        // The recorded time survived too — delete_category never deletes
        // rows — and the surviving goal is still fully usable.
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "Firefox");
        db.update_goal(goals[0].id, "max", "app", "Firefox", "day", 30)
            .unwrap();
    }

    /// Roadmap item 32, migration acceptance: a database frozen at v7
    /// (activity rows with the `manual` flag, a category, rules, projects,
    /// tags, the link tables, bookkeeping 1–7) is upgraded in place —
    /// every v7 table is preserved with its data, and the new goals table
    /// is created and fully usable on the upgraded database without a
    /// reopen. The fixture hand-builds the complete v7-era schema, so v8's
    /// only work is adding the goals table, v9's is adding its
    /// `created_at` column and v10's is adding its claim table.
    #[test]
    fn v7_database_is_upgraded_with_goals() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v7.duckdb");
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
                    is_audio_playing BOOLEAN,
                    category_id INTEGER,
                    id INTEGER,
                    manual BOOLEAN DEFAULT FALSE
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO activityRecords VALUES
                    ('2026-01-01 10:00:00', '2026-01-01 10:05:00',
                     'old title', 'C:\\Program Files\\OldApp\\old.exe', 'OldApp', false, false, NULL, 1, FALSE),
                    ('2026-01-02 10:00:00', '2026-01-02 10:05:00',
                     'typed in', 'C:\\Program Files\\Code\\code.exe', 'Code', false, false, 1, 2, TRUE)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE icons_entries (process_path TEXT PRIMARY KEY, icon_path TEXT)",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO icons_entries VALUES
                    ('C:\\Program Files\\Code\\code.exe', 'icons/code.png')",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categories (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE,
                    color TEXT NOT NULL,
                    productivity_level TEXT
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO categories VALUES (1, 'Work', '#3b82f6', 'productive')",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE categorization_rules (
                    id INTEGER PRIMARY KEY,
                    priority INTEGER NOT NULL,
                    app_pattern TEXT NOT NULL,
                    process_pattern TEXT NOT NULL,
                    title_pattern TEXT NOT NULL,
                    category_id INTEGER NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO categorization_rules VALUES (1, 1, 'Code', '', '', 1)",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE app_settings (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                )",
                params![],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO app_settings VALUES ('theme', 'dark')",
                params![],
            )
            .unwrap();
            conn.execute(
                "CREATE TABLE projects (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE
                )",
                params![],
            )
            .unwrap();
            conn.execute("INSERT INTO projects VALUES (1, 'Autopilot')", params![])
                .unwrap();
            conn.execute(
                "CREATE TABLE tags (
                    id INTEGER PRIMARY KEY,
                    name TEXT NOT NULL UNIQUE
                )",
                params![],
            )
            .unwrap();
            conn.execute("INSERT INTO tags VALUES (1, 'rust')", params![])
                .unwrap();
            for create in [
                "CREATE TABLE entry_projects (
                    entry_id INTEGER NOT NULL, project_id INTEGER NOT NULL
                )",
                "CREATE TABLE entry_tags (
                    entry_id INTEGER NOT NULL, tag_id INTEGER NOT NULL
                )",
                "CREATE TABLE category_projects (
                    category_id INTEGER NOT NULL, project_id INTEGER NOT NULL
                )",
                "CREATE TABLE category_tags (
                    category_id INTEGER NOT NULL, tag_id INTEGER NOT NULL
                )",
            ] {
                conn.execute(create, params![]).unwrap();
            }
            // One row per link table, so the upgrade assertions below can
            // prove each survived rather than merely exists.
            conn.execute("INSERT INTO entry_projects VALUES (2, 1)", params![])
                .unwrap();
            conn.execute("INSERT INTO entry_tags VALUES (2, 1)", params![])
                .unwrap();
            conn.execute("INSERT INTO category_projects VALUES (1, 1)", params![])
                .unwrap();
            conn.execute("INSERT INTO category_tags VALUES (1, 1)", params![])
                .unwrap();
            conn.execute(
                "CREATE TABLE schema_meta (version INTEGER NOT NULL PRIMARY KEY)",
                params![],
            )
            .unwrap();
            for version in 1..=7 {
                conn.execute(
                    &format!("INSERT INTO schema_meta VALUES ({version})"),
                    params![],
                )
                .unwrap();
            }
        }

        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);

        // The goals table did not exist before v8: the migration creates it
        // empty, and every v7 table survived the upgrade with its data —
        // checked row by row, because "the migration only adds a table" is
        // exactly the claim that needs proving.
        assert_eq!(db.list_goals().unwrap().len(), 0);
        let entries = db.all_entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].app_name, "OldApp");
        assert_eq!(entries[1].title, "typed in");
        for (table, expected) in [
            ("activityRecords", 2),
            ("icons_entries", 1),
            ("categories", 1),
            ("categorization_rules", 1),
            ("app_settings", 1),
            ("projects", 1),
            ("tags", 1),
            ("entry_projects", 1),
            ("entry_tags", 1),
            ("category_projects", 1),
            ("category_tags", 1),
            // The fixture's bookkeeping rows 1–7 plus v8's, v9's, v10's
            // and v11's.
            ("schema_meta", 11),
        ] {
            let count: i64 = db
                .conn
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, expected, "{table} did not survive the upgrade");
        }

        // Goals CRUD works on the upgraded database without a reopen: an
        // app goal is accepted, a category goal may reference the
        // pre-existing category, and a duplicate is rejected.
        let app_goal = db.create_goal("min", "app", "Code", "day", 90).unwrap();
        assert_eq!(app_goal.id, 1);
        let cat_goal = db.create_goal("max", "category", "1", "week", 300).unwrap();
        assert_eq!(cat_goal.id, 2);
        let dup = db.create_goal("min", "app", "Code", "day", 45).unwrap_err();
        assert!(
            dup.to_string().contains("already exists"),
            "unexpected error: {dup}"
        );
        db.delete_goal(app_goal.id).unwrap();
        db.delete_goal(cat_goal.id).unwrap();
        assert_eq!(db.list_goals().unwrap().len(), 0);
    }

    // ---- Weekly report (roadmap item 30) ----
    // The report is composed entirely from primitives that are each tested
    // on their own (get_daily_totals, time_split, get_grouped_entry,
    // category_breakdown — see database/report.rs), so these tests check
    // the *composition*: the week window, the previous-week comparison
    // window, and the file the export writes matching the report it came
    // from. Windows are client-computed epoch milliseconds of local
    // midnights, exactly like every other calendar-aware aggregate; the
    // tests use plain UTC midnights because the arithmetic is identical.

    /// Seven consecutive local-midnight day starts, Monday 2026-01-05
    /// through Sunday 2026-01-11, with the exclusive end at Jan 12.
    fn test_week() -> (Vec<i64>, i64) {
        let day_starts: Vec<i64> = (0..7)
            .map(|d| ts(&format!("2026-01-{:02}T00:00:00Z", d + 5)).timestamp_millis())
            .collect();
        let end_ms = ts("2026-01-12T00:00:00Z").timestamp_millis();
        (day_starts, end_ms)
    }

    #[test]
    fn weekly_report_aggregates_a_full_week() {
        let (_dir, db) = test_db();
        // "Focus", not "Work": the initial schema seeds a default "Work"
        // category, and names are unique.
        let focus = db
            .create_category("Focus", "#16a34a", "productive")
            .unwrap();
        // Any app containing "code" lands in Focus; inserted entries are
        // categorized through the same rule path as the collector.
        db.create_categorization_rule(1, "Code", "", "", focus.id)
            .unwrap();

        let (day_starts, end_ms) = test_week();

        // --- Current week ------------------------------------------------
        // 20 minutes of active Code on Monday.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-05T10:00:00Z",
            "2026-01-05T10:20:00Z",
            false,
        ))
        .unwrap();
        // 5 minutes plain idle on Monday: in the totals, out of the lists.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-05T11:00:00Z",
            "2026-01-05T11:05:00Z",
            true,
        ))
        .unwrap();
        // 2 hours of Code straddling the Mon/Tue midnight: one hour per day.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-06T23:00:00Z",
            "2026-01-07T01:00:00Z",
            false,
        ))
        .unwrap();
        // 3 minutes idle Spotify with audio on Thursday: in the totals and
        // the tracked lists, uncategorized (no rule matches).
        let mut audio = entry(
            "Spotify",
            "2026-01-08T12:00:00Z",
            "2026-01-08T12:03:00Z",
            true,
        );
        audio.is_audio_playing = true;
        db.insert_activity_entry(&audio).unwrap();
        // 1 hour of Boundary straddling the week's own start: the
        // Jan 4 23:00–00:00 part belongs to the *previous* week, the
        // Jan 5 00:00–01:00 part to this one.
        db.insert_activity_entry(&entry(
            "Boundary",
            "2026-01-04T23:00:00Z",
            "2026-01-05T01:00:00Z",
            false,
        ))
        .unwrap();

        // --- Previous week only ------------------------------------------
        // 45 minutes inside [Dec 29, Jan 5).
        db.insert_activity_entry(&entry(
            "Old",
            "2025-12-30T10:00:00Z",
            "2025-12-30T10:45:00Z",
            false,
        ))
        .unwrap();

        let report = db.get_weekly_report(&day_starts, end_ms).unwrap();

        // The split counts all recorded time: 20m + 5m + 2h + 3m + 1h.
        assert_eq!(report.total_ms, 208 * 60 * 1000);
        assert_eq!(report.active_ms, 200 * 60 * 1000);
        assert_eq!(report.idle_ms, 8 * 60 * 1000);
        assert_eq!(
            report.active_ms + report.idle_ms,
            report.total_ms,
            "the split is an exact partition of the total"
        );
        // The previous week is the same-length window right before: 45m of
        // Old plus the 23:00–00:00 part of Boundary.
        assert_eq!(report.prev_total_ms, 105 * 60 * 1000);

        // Seven day rows, Monday first, each keyed by its requested start.
        assert_eq!(report.days.len(), 7);
        let day_minutes: Vec<i64> = report.days.iter().map(|d| d.total_ms / 60_000).collect();
        assert_eq!(
            day_minutes,
            vec![85, 60, 60, 3, 0, 0, 0],
            "Mon 85m (20 Code + 5 idle + 1h Boundary), Tue 1h, Wed 1h, Thu 3m, rest empty"
        );
        for (day, start) in report.days.iter().zip(day_starts.iter()) {
            assert_eq!(day.day_start_ms, *start);
        }
        // The days partition the week total — the same invariant the
        // calendar card holds against the dashboard tile.
        let day_sum: i64 = report.days.iter().map(|d| d.total_ms).sum();
        assert_eq!(day_sum, report.total_ms);

        // Top apps follow the tracked predicate: Firefox (plain idle) is
        // out; Code's two sessions merge; ordered biggest first.
        let apps: Vec<(&str, i64)> = report
            .top_apps
            .iter()
            .map(|g| (g.name.as_str(), g.total_ms))
            .collect();
        assert_eq!(
            apps,
            vec![
                ("Code", 140 * 60 * 1000),
                ("Boundary", 60 * 60 * 1000),
                ("Spotify", 3 * 60 * 1000),
            ]
        );
        // Categories: Code under Focus, everything tracked-but-uncategorised
        // (Spotify + Boundary) under "Uncategorized".
        let categories: Vec<(&str, i64)> = report
            .top_categories
            .iter()
            .map(|g| (g.name.as_str(), g.total_ms))
            .collect();
        assert_eq!(
            categories,
            vec![
                ("Focus", 140 * 60 * 1000),
                ("Uncategorized", 63 * 60 * 1000)
            ]
        );
    }

    #[test]
    fn weekly_report_of_an_empty_database_is_zeroed_but_complete() {
        let (_dir, db) = test_db();
        let (day_starts, end_ms) = test_week();
        let report = db.get_weekly_report(&day_starts, end_ms).unwrap();

        // A week with no data still renders: seven complete days of zero,
        // zeroed totals, empty lists — never an error, never missing days.
        assert_eq!(report.days.len(), 7);
        assert!(report.days.iter().all(|d| d.total_ms == 0));
        assert_eq!(report.total_ms, 0);
        assert_eq!(report.active_ms, 0);
        assert_eq!(report.idle_ms, 0);
        assert_eq!(report.prev_total_ms, 0);
        assert!(report.top_apps.is_empty());
        assert!(report.top_categories.is_empty());
    }

    #[test]
    fn weekly_report_rejects_an_inverted_window_and_tolerates_no_days() {
        let (_dir, db) = test_db();
        let (day_starts, end_ms) = test_week();

        // Same validation as get_daily_totals: a non-increasing end fails
        // loudly instead of returning a misleading zeroed report.
        let inverted = db
            .get_weekly_report(&day_starts, day_starts[0])
            .unwrap_err();
        assert!(
            inverted
                .to_string()
                .contains("must be after the last day start"),
            "unexpected error: {inverted}"
        );
        // The end must beat the *last* day start, not the first: a window
        // that ends before Sunday's midnight but after Monday's is still
        // rejected, exactly like the calendar's.
        let partial = db
            .get_weekly_report(&day_starts, day_starts[6])
            .unwrap_err();
        assert!(partial
            .to_string()
            .contains("must be after the last day start"));

        // An empty day list is the tolerated degenerate input: a zeroed
        // report with no days, mirroring get_daily_totals' empty result.
        let empty = db.get_weekly_report(&[], end_ms).unwrap();
        assert!(empty.days.is_empty());
        assert_eq!(empty.total_ms, 0);
        assert!(empty.top_apps.is_empty());
    }

    /// Roadmap item 30 acceptance: the export produces a file that matches
    /// the report data — serialize, write to a real file, read it back and
    /// check every fact against the report the file was built from.
    #[test]
    fn weekly_report_export_files_match_the_report() {
        use crate::core::export::{weekly_report_to_csv, weekly_report_to_json};

        let (dir, db) = test_db();
        // A comma in the app name pins the quoting case end to end: the
        // exported CSV must survive a spreadsheet import.
        db.insert_activity_entry(&entry(
            "Acme, Inc.",
            "2026-01-05T10:00:00Z",
            "2026-01-05T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-06T09:00:00Z",
            "2026-01-06T09:10:00Z",
            true,
        ))
        .unwrap();

        let (day_starts, end_ms) = test_week();
        let report = db.get_weekly_report(&day_starts, end_ms).unwrap();

        // --- CSV: write, read back, every row matches the report --------
        let csv_path = dir.path().join("weekly.csv");
        std::fs::write(&csv_path, weekly_report_to_csv(&report)).unwrap();
        let csv = std::fs::read_to_string(&csv_path).unwrap();
        let mut lines = csv.lines();
        assert_eq!(lines.next(), Some("kind,key,value_ms"));

        // The four scalar rows, in order, with the report's own numbers.
        assert_eq!(
            lines.next(),
            Some(format!("total,,{}", report.total_ms).as_str())
        );
        assert_eq!(
            lines.next(),
            Some(format!("active,,{}", report.active_ms).as_str())
        );
        assert_eq!(
            lines.next(),
            Some(format!("idle,,{}", report.idle_ms).as_str())
        );
        assert_eq!(
            lines.next(),
            Some(format!("prev_total,,{}", report.prev_total_ms).as_str())
        );

        // One day row per day, keyed by the requested day start.
        for day in &report.days {
            assert_eq!(
                lines.next(),
                Some(format!("day,{},{}", day.day_start_ms, day.total_ms).as_str())
            );
        }

        // The tracked-time lists, in report order — the comma-bearing app
        // name arrives RFC 4180-quoted, untouched.
        assert_eq!(
            lines.next(),
            Some("app,\"Acme, Inc.\",1800000"),
            "30 minutes of active time under a quoted name"
        );
        assert_eq!(
            lines.next(),
            Some("category,Uncategorized,1800000"),
            "the only tracked row has no category"
        );
        assert_eq!(
            lines.next(),
            None,
            "the file ends after the last fact — nothing extra"
        );

        // --- JSON: write, read back, the file IS the report -------------
        let json_path = dir.path().join("weekly.json");
        std::fs::write(&json_path, weekly_report_to_json(&report)).unwrap();
        let json = std::fs::read_to_string(&json_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, serde_json::to_value(&report).unwrap());
        // Spot-check the camelCase shape the frontend consumes.
        assert_eq!(parsed["totalMs"], serde_json::json!(report.total_ms));
        assert_eq!(parsed["days"].as_array().unwrap().len(), 7);
        assert_eq!(
            parsed["topApps"][0]["name"],
            serde_json::json!("Acme, Inc.")
        );
    }

    // -----------------------------------------------------------------
    // Goal progress, history and streaks (roadmap item 33)
    // -----------------------------------------------------------------

    /// Anchors the tests below: 2026-01-05 is a Monday, so the week runs
    /// [Jan 5, Jan 12) and "today" is Wednesday Jan 7 — the same
    /// Monday-first week the weekly report is built on. All timestamps are
    /// plain UTC strings; the streak arithmetic uses fixed 24 h / 7-day
    /// steps, so no clock-change subtleties sneak in.
    const DAY_START: &str = "2026-01-07T00:00:00Z";
    const WEEK_START: &str = "2026-01-05T00:00:00Z";

    /// Stamps a goal's `created_at` with a known instant. `create_goal`
    /// binds `Utc::now()`, which is right for the app but useless for
    /// synthetic histories — the streak walk must stop at a *known*
    /// creation moment, so the tests pin it directly.
    fn pin_created_at(db: &Database, id: i64, when: &str) {
        db.conn
            .execute(
                "UPDATE goals SET created_at = epoch_ms(?1) WHERE id = ?2",
                params![epoch_ms(when), id],
            )
            .unwrap();
    }

    /// The counting rule and the streak walk are pure logic, so they get
    /// synthetic cases without a database — including the two edges the
    /// acceptance criterion names: a **missed day** (the run stops) and a
    /// **reset** (a completed period that missed the target zeroes the
    /// streak, no matter how many periods counted before it).
    #[test]
    fn period_counts_and_current_streak_are_pure_logic() {
        let hour = 3_600_000;
        // "min" counts periods that met the target — exactly at the target
        // counts; one minute under does not.
        assert!(Database::period_counts("min", hour, hour));
        assert!(!Database::period_counts("min", hour - 60_000, hour));
        // "max" counts periods that stayed under the limit — hitting the
        // limit *reaches* it, so it does not count.
        assert!(Database::period_counts("max", hour - 60_000, hour));
        assert!(!Database::period_counts("max", hour, hour));
        assert!(!Database::period_counts("max", hour + hour, hour));

        // In-progress period already counting: the streak starts at 1 even
        // with no past at all.
        assert_eq!(Database::current_streak(true, false, &[]), 1);
        // Grace: an in-progress period that has not counted yet neither
        // adds to nor breaks the streak — it holds at the run of counting
        // past periods (here 2), and joins the run once it counts.
        assert_eq!(Database::current_streak(false, false, &[true, true]), 2);
        // A completed counting period adds its own one.
        assert_eq!(Database::current_streak(true, true, &[true]), 2);
        // Reset: a completed period that missed zeroes everything.
        assert_eq!(
            Database::current_streak(false, true, &[true, true, true]),
            0
        );
        // In-progress and not counting with no past: nothing yet.
        assert_eq!(Database::current_streak(false, false, &[]), 0);
        // The past run stops at its first non-counting entry, wherever it
        // sits — a newer miss hides an older count.
        assert_eq!(
            Database::current_streak(true, true, &[true, false, true]),
            2
        );
    }

    /// Progress measures each goal over its own current period: day goals
    /// over `[day_start, day_start + 24 h)`, week goals over the whole
    /// week. The exact `current_ms` values pin down the three things the
    /// scope predicate must get right — **idle time excluded** (audio
    /// aside), **midnight-straddling entries clipped** to the window, and
    /// **categories matched by id** (rename-proof) — plus the `reached`
    /// boundary: `current_ms >= target` is inclusive.
    #[test]
    fn goal_progress_measures_current_periods() {
        let (_dir, db) = test_db();
        let day = epoch_ms(DAY_START);
        let week = epoch_ms(WEEK_START);

        // No goals yet: an empty list, not an error.
        assert!(db.get_goal_progress(day, week).unwrap().is_empty());

        // A midnight-straddling entry: 23:00 yesterday → 01:00 today.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-06T23:00:00Z",
            "2026-01-07T01:00:00Z",
            false,
        ))
        .unwrap();
        // A full active hour today.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-07T09:00:00Z",
            "2026-01-07T10:00:00Z",
            false,
        ))
        .unwrap();
        // An idle half hour with no audio: excluded from tracked time.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-07T10:00:00Z",
            "2026-01-07T10:30:00Z",
            true,
        ))
        .unwrap();
        // An idle quarter hour *with* audio: included (the tracked-time
        // predicate of category_breakdown).
        let mut audio = entry("Code", "2026-01-07T10:30:00Z", "2026-01-07T10:45:00Z", true);
        audio.is_audio_playing = true;
        db.insert_activity_entry(&audio).unwrap();
        // Monday activity: inside the week, outside today.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-05T08:00:00Z",
            "2026-01-05T10:00:00Z",
            false,
        ))
        .unwrap();
        // A little Firefox activity today.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-07T11:00:00Z",
            "2026-01-07T11:20:00Z",
            false,
        ))
        .unwrap();
        // A category goal's material: an entry linked to category 2.
        db.insert_activity_entry(&entry(
            "Outlook",
            "2026-01-07T14:00:00Z",
            "2026-01-07T15:00:00Z",
            false,
        ))
        .unwrap();
        db.conn
            .execute(
                "UPDATE activityRecords SET category_id = 2 WHERE app_name = 'Outlook'",
                params![],
            )
            .unwrap();

        // Code today: 1 h (straddling) + 1 h + 15 min audio = 2 h 15 =
        // 8 100 000 ms. The idle half hour must NOT show up.
        let code_day = db.create_goal("min", "app", "Code", "day", 135).unwrap();
        assert_eq!(code_day.id, 1);
        // A second Code goal shape is impossible (duplicate), so the
        // "not reached" side of the boundary gets a different scope.
        db.create_goal("max", "app", "Code", "day", 90).unwrap();
        db.create_goal("min", "app", "Firefox", "day", 30).unwrap();
        db.create_goal("min", "category", "2", "day", 60).unwrap();
        db.create_goal("min", "app", "Firefox", "week", 140)
            .unwrap();
        db.create_goal("min", "app", "Code", "week", 195).unwrap();

        let progress = db.get_goal_progress(day, week).unwrap();
        assert_eq!(progress.len(), 6);
        // list_goals orders by id and progress keeps that order — the
        // client can pair goals with streaks positionally.
        let ids: Vec<i64> = progress.iter().map(|p| p.goal.id).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 5, 6]);
        let by_id: std::collections::HashMap<i64, _> =
            progress.iter().map(|p| (p.goal.id, p)).collect();

        // min/app/Code/day — 2 h 15 counted, target 2 h 15 → reached
        // *exactly* at the boundary (>= is inclusive).
        let code = by_id[&1];
        assert_eq!(code.current_ms, 8_100_000, "idle time must be excluded");
        assert!(code.reached, "current_ms == target counts as reached");
        // max/app/Code/day — same 2 h 15; the max goal is *over* its 1 h
        // 30 limit, so reached (the limit was hit).
        let code_max = by_id[&2];
        assert_eq!(code_max.current_ms, 8_100_000);
        assert!(code_max.reached);
        // min/app/Firefox/day — 20 min against a 30 min target: not yet.
        let firefox_day = by_id[&3];
        assert_eq!(firefox_day.current_ms, 1_200_000);
        assert!(!firefox_day.reached);
        // min/category/2/day — matched by category_id, so the Outlook
        // entry counts whatever app recorded it.
        let category = by_id[&4];
        assert_eq!(category.current_ms, 3_600_000);
        assert!(category.reached);
        // min/app/Firefox/week — Monday's 2 h + today's 20 min = 2 h 20.
        let firefox_week = by_id[&5];
        assert_eq!(firefox_week.current_ms, 8_400_000);
        assert!(firefox_week.reached, "2 h 20 >= 2 h 20 target");
        // min/app/Code/week — the whole week: 2 h (straddling, fully
        // inside the week) + 1 h + 15 min = 3 h 15.
        let code_week = by_id[&6];
        assert_eq!(code_week.current_ms, 11_700_000);
        assert!(code_week.reached);

        // The windows are validated: a day outside the given week is a
        // friendly error, not a silently wrong measurement.
        let next_week = epoch_ms("2026-01-12T00:00:00Z");
        let err = db.get_goal_progress(day, next_week).unwrap_err();
        assert!(
            err.to_string().contains("not inside the week starting"),
            "unexpected error: {err}"
        );
    }

    /// History is always per-day — for `"week"` goals too: the daily
    /// contributions that add up to the week. Points come back in the
    /// order of the caller's day starts (the client owns the calendar),
    /// days without tracked time are honest zeros, an empty request is an
    /// empty history, and a missing goal fails with QueryReturnedNoRows —
    /// the signal the command layer maps to "Goal {id} does not exist".
    #[test]
    fn goal_history_reports_daily_points_for_both_kinds() {
        let (_dir, db) = test_db();

        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-06T23:00:00Z",
            "2026-01-07T01:00:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-07T09:00:00Z",
            "2026-01-07T10:00:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-08T09:00:00Z",
            "2026-01-08T10:00:00Z",
            true,
        ))
        .unwrap(); // idle, no audio → Thursday stays 0
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-05T08:00:00Z",
            "2026-01-05T10:00:00Z",
            false,
        ))
        .unwrap();

        let day_goal = db.create_goal("min", "app", "Code", "day", 135).unwrap();
        let week_goal = db
            .create_goal("min", "app", "Firefox", "week", 140)
            .unwrap();

        // Wednesday, Monday and Tuesday — the caller's (deliberately
        // unsorted) order must come back as-is.
        let wed = epoch_ms(DAY_START);
        let mon = epoch_ms("2026-01-05T00:00:00Z");
        let tue = epoch_ms("2026-01-06T00:00:00Z");
        let thu = epoch_ms("2026-01-08T00:00:00Z");
        let history = db
            .get_goal_history(day_goal.id, &[wed, mon, tue, thu])
            .unwrap();
        assert_eq!(
            history.iter().map(|p| p.day_start_ms).collect::<Vec<_>>(),
            vec![wed, mon, tue, thu],
            "points keep the requested order"
        );
        // The midnight-straddling entry splits: 1 h lands on Tuesday,
        // 1 h on Wednesday (which also holds the full 09:00–10:00 hour).
        assert_eq!(history[0].total_ms, 7_200_000, "Wednesday");
        assert_eq!(history[1].total_ms, 0, "Monday has no Code time");
        assert_eq!(history[2].total_ms, 3_600_000, "Tuesday");
        // An idle-only day is a zero, not an error and not a guess.
        assert_eq!(history[3].total_ms, 0, "Thursday");

        // The week goal's history is also per-day: Monday's 2 h, and
        // nothing on the days without Firefox time.
        let firefox_history = db.get_goal_history(week_goal.id, &[mon, tue, wed]).unwrap();
        assert_eq!(firefox_history[0].total_ms, 7_200_000, "Monday");
        assert_eq!(firefox_history[1].total_ms, 0, "Tuesday");
        assert_eq!(firefox_history[2].total_ms, 0, "Wednesday");

        // An empty request is an empty history — and still validates the
        // goal exists.
        assert!(db.get_goal_history(day_goal.id, &[]).unwrap().is_empty());
        let is_no_rows = |e: Box<dyn std::error::Error>| {
            e.downcast_ref::<duckdb::Error>()
                .is_some_and(|err| matches!(err, duckdb::Error::QueryReturnedNoRows))
        };
        assert!(is_no_rows(
            db.get_goal_history(9999, &[mon, tue, wed]).unwrap_err()
        ));
        assert!(is_no_rows(db.get_goal_history(9999, &[]).unwrap_err()));
    }

    /// Streaks walk back period by period from the present: consecutive
    /// counting periods extend the streak, the first period that did not
    /// count stops it, and the walk never crosses the goal's creation —
    /// which is what keeps a `"max"` goal's streak from inflating over the
    /// quiet pre-creation weeks that look identical to kept limits.
    #[test]
    fn goal_streaks_count_consecutive_periods() {
        let (_dir, db) = test_db();
        let day = epoch_ms(DAY_START);
        let week = epoch_ms(WEEK_START);
        let now = epoch_ms("2026-01-07T12:00:00Z");

        // --- day goals -------------------------------------------------
        // Three consecutive days at or over the target, today included.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-05T09:00:00Z",
            "2026-01-05T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-06T09:00:00Z",
            "2026-01-06T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-07T09:00:00Z",
            "2026-01-07T10:30:00Z",
            false,
        ))
        .unwrap();
        let code_goal = db.create_goal("min", "app", "Code", "day", 60).unwrap();
        pin_created_at(&db, code_goal.id, "2026-01-04T00:00:00Z");

        // Firefox kept its limit Jan 5 and Jan 7 but **missed Jan 6** —
        // the missed day breaks the streak at 1 (the "missed days" edge).
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-05T09:00:00Z",
            "2026-01-05T10:00:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Firefox",
            "2026-01-07T09:00:00Z",
            "2026-01-07T09:45:00Z",
            false,
        ))
        .unwrap();
        let firefox_goal = db.create_goal("min", "app", "Firefox", "day", 30).unwrap();
        pin_created_at(&db, firefox_goal.id, "2026-01-04T00:00:00Z");

        let streaks = db.get_goal_streaks(day, week, now).unwrap();
        let by_id: std::collections::HashMap<i64, i64> = streaks
            .iter()
            .map(|s| (s.goal_id, s.current_streak))
            .collect();
        assert_eq!(by_id[&code_goal.id], 3, "Jan 5–7 consecutive, Jan 4 empty");
        assert_eq!(by_id[&firefox_goal.id], 1, "the missed Jan 6 breaks it");

        // --- grace: an in-progress period that has not counted yet -----
        // Editor met the target Jan 4–6; today it is only at 30 min of a
        // 60 min target. The day is not over, so the streak neither
        // grows nor breaks — it holds at 3 until the day counts.
        db.insert_activity_entry(&entry(
            "Editor",
            "2026-01-04T09:00:00Z",
            "2026-01-04T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Editor",
            "2026-01-05T09:00:00Z",
            "2026-01-05T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Editor",
            "2026-01-06T09:00:00Z",
            "2026-01-06T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Editor",
            "2026-01-07T09:00:00Z",
            "2026-01-07T09:30:00Z",
            false,
        ))
        .unwrap();
        let editor_goal = db.create_goal("min", "app", "Editor", "day", 60).unwrap();
        pin_created_at(&db, editor_goal.id, "2026-01-01T00:00:00Z");
        let streaks = db.get_goal_streaks(day, week, now).unwrap();
        let editor = streaks
            .iter()
            .find(|s| s.goal_id == editor_goal.id)
            .unwrap()
            .current_streak;
        assert_eq!(editor, 3, "the unfinished day neither extends nor breaks");

        // Finish the day: the in-progress period starts counting and the
        // streak grows to 4.
        db.insert_activity_entry(&entry(
            "Editor",
            "2026-01-07T10:00:00Z",
            "2026-01-07T11:00:00Z",
            false,
        ))
        .unwrap();
        let streaks = db.get_goal_streaks(day, week, now).unwrap();
        let editor = streaks
            .iter()
            .find(|s| s.goal_id == editor_goal.id)
            .unwrap()
            .current_streak;
        assert_eq!(editor, 4, "the counting day joins the run");

        // --- reset: a completed period that missed ----------------------
        // get_goal_streaks always queries "now" inside the current period,
        // so the completed-miss branch is reached by asking directly —
        // with `now_ms` on Jan 8, Jan 7 is a completed period for the
        // Writer goal that missed its target: the streak resets to 0 even
        // though Jan 5–6 counted.
        db.insert_activity_entry(&entry(
            "Writer",
            "2026-01-05T09:00:00Z",
            "2026-01-05T10:30:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Writer",
            "2026-01-06T09:00:00Z",
            "2026-01-06T10:30:00Z",
            false,
        ))
        .unwrap();
        let writer_goal = db.create_goal("min", "app", "Writer", "day", 60).unwrap();
        pin_created_at(&db, writer_goal.id, "2026-01-01T00:00:00Z");
        let writer = db
            .goal_streak(&writer_goal, day, week, epoch_ms("2026-01-08T12:00:00Z"))
            .unwrap();
        assert_eq!(writer, 0, "a completed miss resets the streak to zero");

        // --- the creation boundary caps the walk -------------------------
        // A max goal's quiet pre-creation weeks look exactly like kept
        // limits, so without the boundary the streak would inflate. With
        // `created_at` pinned to mid-current-week (Jan 7), the walk stops
        // immediately: streak 1. Pinned back to Dec 20 (2025), the Dec 29
        // session stays under the 600-minute cap and the two weeks behind
        // it are empty — all three count and the streak is 4, which is
        // what the boundary makes honest.
        db.insert_activity_entry(&entry(
            "Firefox",
            "2025-12-29T09:00:00Z",
            "2025-12-29T11:00:00Z",
            false,
        ))
        .unwrap();
        let quiet_goal = db
            .create_goal("max", "app", "Firefox", "week", 600)
            .unwrap();
        pin_created_at(&db, quiet_goal.id, "2026-01-07T00:00:00Z");
        let streak = db.goal_streak(&quiet_goal, day, week, now).unwrap();
        assert_eq!(streak, 1, "the walk stops at creation");
        pin_created_at(&db, quiet_goal.id, "2025-12-20T00:00:00Z");
        let streak = db.goal_streak(&quiet_goal, day, week, now).unwrap();
        assert_eq!(streak, 4, "without the boundary it inflates");

        // --- validation ---------------------------------------------------
        let outside_day = epoch_ms("2026-01-09T00:00:00Z");
        let err = db.get_goal_streaks(day, week, outside_day).unwrap_err();
        assert!(
            err.to_string().contains("not inside the day starting"),
            "unexpected error: {err}"
        );
        let next_week = epoch_ms("2026-01-12T00:00:00Z");
        let err = db.get_goal_streaks(day, next_week, now).unwrap_err();
        assert!(
            err.to_string().contains("not inside the week starting"),
            "unexpected error: {err}"
        );
    }

    /// Week goals get the same period-by-period walk, anchored on the
    /// client's Monday: three consecutive counting weeks (the current one
    /// and two pinned-back ones) with the walk stopping at the first empty
    /// week before the creation date.
    #[test]
    fn week_goal_streaks_walk_back_in_week_steps() {
        let (_dir, db) = test_db();
        let day = epoch_ms(DAY_START);
        let week = epoch_ms(WEEK_START);
        let now = epoch_ms("2026-01-07T12:00:00Z");

        // Current week [Jan 5, Jan 12): 3 h 15 of Code.
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-06T23:00:00Z",
            "2026-01-07T01:00:00Z",
            false,
        ))
        .unwrap();
        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-07T09:00:00Z",
            "2026-01-07T10:00:00Z",
            false,
        ))
        .unwrap();
        let mut audio = entry("Code", "2026-01-07T10:30:00Z", "2026-01-07T10:45:00Z", true);
        audio.is_audio_playing = true;
        db.insert_activity_entry(&audio).unwrap();
        // Previous week [Dec 29, Jan 5): 3 h. (December **2025** — the
        // anchor week is January 2026.)
        db.insert_activity_entry(&entry(
            "Code",
            "2025-12-30T09:00:00Z",
            "2025-12-30T12:00:00Z",
            false,
        ))
        .unwrap();
        // Two weeks before [Dec 22, Dec 29): exactly the 2 h target.
        db.insert_activity_entry(&entry(
            "Code",
            "2025-12-24T09:00:00Z",
            "2025-12-24T11:00:00Z",
            false,
        ))
        .unwrap();

        let goal = db.create_goal("min", "app", "Code", "week", 120).unwrap();
        pin_created_at(&db, goal.id, "2025-12-20T00:00:00Z");

        let streaks = db.get_goal_streaks(day, week, now).unwrap();
        assert_eq!(streaks.len(), 1);
        assert_eq!(
            streaks[0].current_streak, 3,
            "three consecutive counting weeks, then the empty [Dec 15, Dec 22) stops the walk"
        );
    }

    /// A hand-edited database can hold a goal the API would never accept
    /// (an unknown scope type, an unparseable category id, a period
    /// outside the constants). One corrupt goal must degrade — 0 minutes,
    /// a debug log, the rest of the list still answering — not take the
    /// whole progress query down.
    #[test]
    fn corrupt_goals_degrade_instead_of_failing() {
        let (_dir, db) = test_db();
        let day = epoch_ms(DAY_START);
        let week = epoch_ms(WEEK_START);

        db.insert_activity_entry(&entry(
            "Code",
            "2026-01-07T09:00:00Z",
            "2026-01-07T10:00:00Z",
            false,
        ))
        .unwrap();

        // Raw rows the validation layer would never produce.
        for (id, scope_type, scope_value, period) in [
            (90i64, "workspace", "Files", "day"),
            (91, "category", "not-a-number", "day"),
            (92, "app", "Code", "fortnight"),
        ] {
            db.conn
                .execute(
                    "INSERT INTO goals (id, kind, scope_type, scope_value, period, target_minutes, created_at) \
                     VALUES (?1, 'min', ?2, ?3, ?4, 60, '2026-01-01 00:00:00')",
                    params![id, scope_type, scope_value, period],
                )
                .unwrap();
        }
        // A goal whose `created_at` is NULL — only a hand-edited database
        // produces one; the streak walk must degrade, not fail.
        db.conn
            .execute(
                "INSERT INTO goals (id, kind, scope_type, scope_value, period, target_minutes, created_at) \
                 VALUES (93, 'min', 'app', 'Code', 'day', 9999, NULL)",
                params![],
            )
            .unwrap();
        // A max goal with an ancient `created_at` — the walk is capped, so
        // it answers in bounded time instead of walking back to year 1.
        db.conn
            .execute(
                "INSERT INTO goals (id, kind, scope_type, scope_value, period, target_minutes, created_at) \
                 VALUES (94, 'max', 'app', 'Code', 'week', 1000000, '0001-01-01 00:00:00')",
                params![],
            )
            .unwrap();

        let progress = db.get_goal_progress(day, week).unwrap();
        assert_eq!(progress.len(), 5, "only the five corrupt goals exist");
        // The unknown scope type counts 0 — the list still answers.
        let unknown = progress.iter().find(|p| p.goal.id == 90).unwrap();
        assert_eq!(unknown.current_ms, 0);
        assert!(!unknown.reached);
        // The unparseable category id counts 0 too.
        let unparseable = progress.iter().find(|p| p.goal.id == 91).unwrap();
        assert_eq!(unparseable.current_ms, 0);
        // An unknown period falls back to the day window: the 1 h Code
        // entry today is measured as a day, not a week.
        let fortnight = progress.iter().find(|p| p.goal.id == 92).unwrap();
        assert_eq!(fortnight.current_ms, 3_600_000);
        assert!(fortnight.reached, "1 h >= 60 min target");
        // The NULL-created goal still measures normally — the degrade is
        // about the *walk*, not the scope math.
        let null_created = progress.iter().find(|p| p.goal.id == 93).unwrap();
        assert_eq!(null_created.current_ms, 3_600_000);
        assert!(!null_created.reached, "1 h < 9999 min");
        // The ancient-created max goal measures the current week.
        let ancient = progress.iter().find(|p| p.goal.id == 94).unwrap();
        assert_eq!(ancient.current_ms, 3_600_000);
        assert!(!ancient.reached, "1 h < 1 000 000 min");

        // Streaks survive the corrupt rows as well — every corrupt goal
        // answers instead of the query failing, with the degrade
        // semantics pinned down by value:
        let streaks = db.get_goal_streaks(day, week, day).unwrap();
        assert_eq!(streaks.len(), 5);
        let by_id: std::collections::HashMap<i64, _> =
            streaks.iter().map(|s| (s.goal_id, s)).collect();
        // 90/91: 0 minutes against a 60 min target — the in-progress
        // period has not counted yet (grace) and yesterday's empty period
        // breaks the walk → 0.
        assert_eq!(by_id[&90].current_streak, 0);
        assert_eq!(by_id[&91].current_streak, 0);
        // 92: today's 1 h meets the 60 min target → 1; the walk stops at
        // yesterday's empty period.
        assert_eq!(by_id[&92].current_streak, 1);
        // 93: NULL created_at — the walk degrades to the current period
        // (which has not counted yet) instead of failing the call.
        assert_eq!(by_id[&93].current_streak, 0);
        // 94: ancient created_at on a max goal — the walk is capped at
        // MAX_STREAK_PERIODS past periods, all of them counting (empty
        // weeks stay under the limit): 1 + the cap.
        assert_eq!(
            by_id[&94].current_streak,
            Database::MAX_STREAK_PERIODS + 1,
            "the ancient created_at must degrade to the bounded walk"
        );
    }

    /// Migration acceptance for roadmap item 33: a database frozen at v8
    /// — every table the v8 code created, the `goals` rows already
    /// carrying data, bookkeeping 1–8 — is upgraded in place. The fixture
    /// is produced by opening a current database and dropping `goals.
    /// created_at`, the `goal_notifications` and `daily_summaries` tables
    /// and their bookkeeping rows: exactly the v8 state, without
    /// hand-writing a twelve-table schema the v7 test already covers.
    #[test]
    fn v8_database_is_upgraded_with_created_at() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v8.duckdb");

        // Build a current (v11) database with data, then roll it back to
        // the v8 state: no `created_at` column, no `goal_notifications`
        // table, no `daily_summaries` table, no bookkeeping rows 9, 10
        // and 11.
        let before = Utc::now().timestamp_millis();
        {
            let db = Database::open(&path).unwrap();
            db.insert_activity_entry(&entry(
                "Code",
                "2026-01-07T09:00:00Z",
                "2026-01-07T10:00:00Z",
                false,
            ))
            .unwrap();
            let goal = db.create_goal("min", "app", "Code", "day", 90).unwrap();
            assert_eq!(goal.id, 1);
            drop(db);
        }
        {
            let conn = duckdb::Connection::open(&path).unwrap();
            conn.execute("ALTER TABLE goals DROP COLUMN created_at", params![])
                .unwrap();
            conn.execute("DROP TABLE goal_notifications", params![])
                .unwrap();
            conn.execute("DROP TABLE IF EXISTS daily_summaries", params![])
                .unwrap();
            // All three rows (9, 10 and 11) go: leaving any of them in
            // place would keep MAX(version) high enough that v9 would
            // never re-run.
            conn.execute("DELETE FROM schema_meta WHERE version >= 9", params![])
                .unwrap();
            // The fixture really is v8-shaped now.
            let column: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('goals') WHERE name = 'created_at'",
                    params![],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(column, 0, "the fixture must lack the v9 column");
            let claims_table: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM information_schema.tables \
                     WHERE table_name = 'goal_notifications'",
                    params![],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(claims_table, 0, "the fixture must lack the v10 table");
            let summaries_table: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM information_schema.tables \
                     WHERE table_name = 'daily_summaries'",
                    params![],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(summaries_table, 0, "the fixture must lack the v11 table");
        }

        // The upgrade: version 11, the goal survives with a backfilled
        // `created_at`, and the entry is untouched.
        let after = Utc::now().timestamp_millis();
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        let goals = db.list_goals().unwrap();
        assert_eq!(goals.len(), 1);
        assert_eq!(goals[0].scope_value, "Code");
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "Code");
        let backfilled: (bool, i64) = db
            .conn
            .query_row(
                "SELECT created_at IS NOT NULL, epoch_ms(created_at) FROM goals WHERE id = 1",
                params![],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert!(backfilled.0, "the backfill must not leave NULLs");
        assert!(
            backfilled.1 >= before && backfilled.1 <= after + 300_000,
            "the backfill is the migration moment in UTC (a local-time \
             backfill would sit an hour off `after` on this machine)"
        );

        // The new features work on the upgraded database without a
        // reopen: a fresh goal gets an explicit `created_at`, progress
        // and streaks answer.
        let fresh = db
            .create_goal("max", "app", "Firefox", "week", 600)
            .unwrap();
        assert_eq!(fresh.id, 2);
        let fresh_created: i64 = db
            .conn
            .query_row(
                "SELECT epoch_ms(created_at) FROM goals WHERE id = 2",
                params![],
                |row| row.get(0),
            )
            .unwrap();
        assert!(fresh_created >= before && fresh_created <= after + 300_000);
        let progress = db
            .get_goal_progress(epoch_ms(DAY_START), epoch_ms(WEEK_START))
            .unwrap();
        assert_eq!(progress.len(), 2);
        let streaks = db
            .get_goal_streaks(
                epoch_ms(DAY_START),
                epoch_ms(WEEK_START),
                epoch_ms("2026-01-07T12:00:00Z"),
            )
            .unwrap();
        assert_eq!(streaks.len(), 2);

        // Crash retry: bookkeeping rows 9, 10 and 11 lost but the schema
        // present — the reruns are no-op DDL and each row lands exactly
        // once.
        db.conn
            .execute("DELETE FROM schema_meta WHERE version >= 9", params![])
            .unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", params![], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(meta_rows, 11, "the rerun must not duplicate bookkeeping");
        let goals = db.list_goals().unwrap();
        assert_eq!(goals.len(), 2, "goals survive the retry");
    }

    // -----------------------------------------------------------------
    // Goal notifications (roadmap item 34)
    // -----------------------------------------------------------------

    /// Migration acceptance for roadmap item 34: a database frozen at v9
    /// — every table the v9 code created, the `goals` rows already carrying
    /// data, bookkeeping 1–9 — is upgraded in place. Same fixture recipe
    /// as the v8 test: open a current database, then drop the v10 table
    /// and its bookkeeping row, which is exactly the v9 state.
    #[test]
    fn v9_database_is_upgraded_with_goal_notifications() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v9.duckdb");

        // Build a v11 database with data, then roll it back to the v9
        // state: no `goal_notifications` table, no `daily_summaries`
        // table, no bookkeeping rows 10 and 11.
        {
            let db = Database::open(&path).unwrap();
            db.insert_activity_entry(&entry(
                "Code",
                "2026-01-07T09:00:00Z",
                "2026-01-07T10:00:00Z",
                false,
            ))
            .unwrap();
            let goal = db.create_goal("min", "app", "Code", "day", 90).unwrap();
            assert_eq!(goal.id, 1);
            drop(db);
        }
        {
            let conn = duckdb::Connection::open(&path).unwrap();
            conn.execute("DROP TABLE IF EXISTS goal_notifications", params![])
                .unwrap();
            conn.execute("DROP TABLE IF EXISTS daily_summaries", params![])
                .unwrap();
            // Both v10 and v11 go: with row 11 left in place MAX(version)
            // would read 11 and v10 would never re-run, leaving the tables
            // missing under a version-11 stamp.
            conn.execute("DELETE FROM schema_meta WHERE version >= 10", params![])
                .unwrap();
            // The fixture really is v9-shaped now.
            let tables: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM duckdb_tables() WHERE table_name = 'goal_notifications'",
                    params![],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(tables, 0, "the fixture must lack the v10 table");
            let summaries: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM duckdb_tables() WHERE table_name = 'daily_summaries'",
                    params![],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(summaries, 0, "the fixture must lack the v11 table");
        }

        // The upgrade: version 11, the goal and the entry untouched, and
        // both claim machines work on the upgraded database.
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        let goals = db.list_goals().unwrap();
        assert_eq!(goals.len(), 1);
        assert_eq!(goals[0].scope_value, "Code");
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "Code");
        assert!(
            db.claim_goal_notification(1, 1_767_577_200_000).unwrap(),
            "the first claim fires on the upgraded database"
        );
        assert!(!db.claim_goal_notification(1, 1_767_577_200_000).unwrap());
        assert!(
            db.claim_daily_summary(1_767_577_200_000).unwrap(),
            "the v11 claim also fires on the upgraded database"
        );
        assert!(!db.claim_daily_summary(1_767_577_200_000).unwrap());

        // Crash retry: bookkeeping rows 10 and 11 lost but the tables
        // present — the reruns are no-op DDL and each row lands exactly
        // once.
        db.conn
            .execute("DELETE FROM schema_meta WHERE version >= 10", params![])
            .unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", params![], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(meta_rows, 11, "the rerun must not duplicate bookkeeping");
        assert!(
            !db.claim_goal_notification(1, 1_767_577_200_000).unwrap(),
            "the claim survives the retry"
        );
        assert!(
            !db.claim_daily_summary(1_767_577_200_000).unwrap(),
            "the summary claim survives the retry too"
        );
    }

    /// The claim is the dedup heart of item 34: first claim for a
    /// `(goal, period)` fires, a repeat does not, and the period and the
    /// goal are independent keys.
    #[test]
    fn claim_goal_notification_fires_once_per_period() {
        let (_dir, db) = test_db();
        let first = db.create_goal("min", "app", "Code", "day", 90).unwrap();
        let second = db
            .create_goal("max", "app", "Browser", "week", 600)
            .unwrap();
        assert_eq!((first.id, second.id), (1, 2));

        // Opaque epoch-ms keys: the calendar math that produces them
        // lives in the collector and is tested there.
        const PERIOD_A: i64 = 1_767_577_200_000;
        const PERIOD_B: i64 = PERIOD_A + 86_400_000;

        assert!(db.claim_goal_notification(1, PERIOD_A).unwrap());
        assert!(
            !db.claim_goal_notification(1, PERIOD_A).unwrap(),
            "the same period never claims twice"
        );
        assert!(
            db.claim_goal_notification(1, PERIOD_B).unwrap(),
            "the next period claims independently"
        );
        assert!(
            db.claim_goal_notification(2, PERIOD_A).unwrap(),
            "another goal claims independently"
        );
        assert!(!db.claim_goal_notification(2, PERIOD_A).unwrap());

        let rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM goal_notifications",
                params![],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 3, "one row per distinct (goal, period) claim");
        let unstamped: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM goal_notifications WHERE notified_at IS NULL",
                params![],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unstamped, 0, "every claim is stamped");
    }

    /// `delete_goal` takes the claims with it: ids are reused via
    /// `MAX(id) + 1`, and a stale claim for a reused id would suppress
    /// the new goal's first notification.
    #[test]
    fn delete_goal_clears_notification_claims() {
        let (_dir, db) = test_db();
        let goal = db.create_goal("min", "app", "Code", "day", 90).unwrap();
        assert_eq!(goal.id, 1);
        const PERIOD: i64 = 1_767_577_200_000;
        assert!(db.claim_goal_notification(1, PERIOD).unwrap());

        db.delete_goal(1).unwrap();
        let rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM goal_notifications WHERE goal_id = 1",
                params![],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0, "claims die with their goal");

        // The deleted id is the next one handed out — and the new goal
        // claiming the same period must fire again.
        let fresh = db.create_goal("min", "app", "Code", "day", 90).unwrap();
        assert_eq!(fresh.id, 1, "ids are reused via MAX(id) + 1");
        assert!(
            db.claim_goal_notification(1, PERIOD).unwrap(),
            "a reused id claims again"
        );
    }

    /// `delete_category` deletes category-scoped goals, so their claims
    /// must die with them — the same id-reuse hazard as `delete_goal`:
    /// the deleted goal's id is handed to the next goal created, and a
    /// stale claim would suppress that goal's first notification.
    #[test]
    fn delete_category_clears_notification_claims() {
        let (_dir, db) = test_db();
        let category = db
            .create_category("Focus", "#16a34a", "productive")
            .unwrap();
        let goal = db
            .create_goal("min", "category", &category.id.to_string(), "day", 90)
            .unwrap();
        assert_eq!(goal.id, 1);
        const PERIOD: i64 = 1_767_577_200_000;
        assert!(db.claim_goal_notification(1, PERIOD).unwrap());

        db.delete_category(category.id).unwrap();
        let rows: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM goal_notifications WHERE goal_id = 1",
                params![],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(rows, 0, "claims die with their goal's category");

        // The deleted goal's id is the next one handed out — and the new
        // goal claiming the same period must fire again.
        let fresh = db.create_goal("min", "app", "Code", "day", 90).unwrap();
        assert_eq!(fresh.id, 1, "ids are reused via MAX(id) + 1");
        assert!(
            db.claim_goal_notification(1, PERIOD).unwrap(),
            "a reused id claims again"
        );
    }

    // -----------------------------------------------------------------
    // Daily summaries (roadmap item 37)
    // -----------------------------------------------------------------

    /// Migration acceptance for roadmap item 37: a database frozen at v10
    /// — every table the v10 code created, the `goals` rows already
    /// carrying data, bookkeeping 1–10 — is upgraded in place. Same fixture
    /// recipe as the v9 test: open a current database, then drop the v11
    /// table and its bookkeeping row, which is exactly the v10 state.
    #[test]
    fn v10_database_is_upgraded_with_daily_summaries() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("v10.duckdb");

        // Build a v11 database with data, then roll it back to the v10
        // state: no `daily_summaries` table, no bookkeeping row 11.
        {
            let db = Database::open(&path).unwrap();
            db.insert_activity_entry(&entry(
                "Code",
                "2026-01-07T09:00:00Z",
                "2026-01-07T10:00:00Z",
                false,
            ))
            .unwrap();
            let goal = db.create_goal("min", "app", "Code", "day", 90).unwrap();
            assert_eq!(goal.id, 1);
            drop(db);
        }
        {
            let conn = duckdb::Connection::open(&path).unwrap();
            conn.execute("DROP TABLE IF EXISTS daily_summaries", params![])
                .unwrap();
            conn.execute("DELETE FROM schema_meta WHERE version >= 11", params![])
                .unwrap();
            // The fixture really is v10-shaped now.
            let tables: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM duckdb_tables() WHERE table_name = 'daily_summaries'",
                    params![],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(tables, 0, "the fixture must lack the v11 table");
        }

        // The upgrade: version 11, the entry and the goal untouched, and
        // the v10 claim machinery still works on the upgraded database.
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "Code");
        assert_eq!(db.list_goals().unwrap().len(), 1);
        assert!(
            db.claim_goal_notification(1, 1_767_577_200_000).unwrap(),
            "the v10 claim survives the v11 upgrade"
        );
        assert!(
            db.claim_daily_summary(1_767_577_200_000).unwrap(),
            "the first summary claim fires on the upgraded database"
        );
        assert!(!db.claim_daily_summary(1_767_577_200_000).unwrap());

        // Crash retry: bookkeeping row 11 lost but the table present —
        // the rerun is a no-op DDL and the row lands exactly once.
        db.conn
            .execute("DELETE FROM schema_meta WHERE version >= 11", params![])
            .unwrap();
        drop(db);
        let db = Database::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), 11);
        let meta_rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM schema_meta", params![], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(meta_rows, 11, "the rerun must not duplicate bookkeeping");
        assert!(
            !db.claim_daily_summary(1_767_577_200_000).unwrap(),
            "the claim survives the retry"
        );
    }

    /// The dedup heart of item 37: the first claim for a day fires, a
    /// repeat does not, and each day is an independent key.
    #[test]
    fn claim_daily_summary_fires_once_per_day() {
        let (_dir, db) = test_db();

        // Opaque epoch-ms day anchors: the local-midnight calendar math
        // that produces them lives in the collector and is tested there.
        const DAY_A: i64 = 1_767_577_200_000;
        const DAY_B: i64 = DAY_A + 86_400_000;

        assert!(db.claim_daily_summary(DAY_A).unwrap());
        assert!(
            !db.claim_daily_summary(DAY_A).unwrap(),
            "the same day never summarizes twice"
        );
        assert!(
            db.claim_daily_summary(DAY_B).unwrap(),
            "the next day claims independently"
        );

        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM daily_summaries", params![], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 2, "one row per distinct day claim");
        let unstamped: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM daily_summaries WHERE notified_at IS NULL",
                params![],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unstamped, 0, "every claim is stamped");
    }
}
