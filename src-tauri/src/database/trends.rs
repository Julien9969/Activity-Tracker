//! Trends sessions (roadmap item 27): the tracked sessions of one
//! window, handed to the frontend, which buckets them by local hour and
//! day of week, picks the longest focus blocks and counts app switches.
//!
//! All four trends share one definition of the data: sessions that
//! *start* inside the half-open window `[start_time_ms, end_time_ms)`,
//! are **tracked** (`is_idle = 0 OR is_audio_playing = 1`, the same
//! predicate as [`super::Database::get_grouped_entry`] and the
//! dashboard's top lists) and have a recorded `end_time`. A row whose
//! `is_idle` flag is NULL matches neither side of that raw predicate and
//! is therefore excluded — the app's write paths always set the flag,
//! and while the timeline and the dashboard's active/idle split
//! deliberately `COALESCE(is_idle, FALSE)` (NULL counts as active),
//! trends sticks to the raw sibling predicate; a test pins this.
//! Sessions come back whole — `duration_ms` is never clipped — ordered by
//! `(start_time, id)`, so a stable client-side sort by start preserves
//! the exact chain order the switching count needs.
//!
//! Why no SQL here touches a time zone: bucketing by *local* hour needs
//! a zone database, which for DuckDB means the ICU extension — not part
//! of the statically linked build, and loading it at runtime would mean
//! a network connection the app must never make (nor may it rely on the
//! extension autoloading on a fresh machine). The client buckets with
//! its own clock instead, DST correct by construction, the same way it
//! computes every calendar boundary; see DECISIONS.md.

use super::Database;
use crate::shared::structs::TrendSession;

impl Database {
    /// The tracked sessions starting in `[start_time_ms, end_time_ms)`
    /// (roadmap item 27), ordered by `(start_time, id)`. An empty or
    /// inverted window simply matches nothing — the SQL predicate covers
    /// it, no special case needed.
    pub fn get_trends_sessions(
        &self,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> std::result::Result<Vec<TrendSession>, Box<dyn std::error::Error>> {
        let sql = "
            SELECT app_name, title,
                   epoch_ms(start_time) AS start_ms,
                   epoch_ms(end_time) - epoch_ms(start_time) AS duration_ms
            FROM activityRecords
            WHERE (is_idle = 0 OR is_audio_playing = 1)
              AND end_time IS NOT NULL
              AND epoch_ms(start_time) >= ?1
              AND epoch_ms(start_time) < ?2
            ORDER BY start_time, id";
        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(duckdb::params![start_time_ms, end_time_ms])?;
        let mut sessions = Vec::new();
        while let Some(row) = rows.next()? {
            sessions.push(TrendSession {
                app_name: row.get(0)?,
                title: row.get(1)?,
                start_ms: row.get(2)?,
                duration_ms: row.get(3)?,
            });
        }
        Ok(sessions)
    }
}
