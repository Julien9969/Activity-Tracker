//! Timeline queries (activity blocks for a given window).
//!
//! Roadmap item 24: the timeline page renders one block per recorded
//! session, so this module answers "which sessions overlap the window,
//! clipped to it". The window is half-open `[start_time_ms, end_time_ms)`
//! in epoch milliseconds, computed by the caller from *local* day
//! boundaries — the backend never derives calendar days itself, exactly
//! like [`Database::get_grouped_entry`] and [`Database::get_dashboard_summary`].

use super::Database;
use crate::shared::structs::TimelineSession;

impl Database {
    /// Every recorded session overlapping `[start_time_ms, end_time_ms)`,
    /// each clipped to the window and ordered by clipped start time.
    ///
    /// Clipping uses the same `LEAST`/`GREATEST` pattern as the aggregate
    /// queries, and the `WHERE` clause keeps only strictly positive
    /// overlaps, so boundary-touching rows drop out and a session
    /// straddling midnight appears once per day it touches — with the
    /// displayed bounds being its part *inside* the window. Idle rows are
    /// included (the timeline styles them apart); a NULL `is_idle` flag
    /// counts as active via `COALESCE`, matching the dashboard partition.
    pub fn get_timeline_sessions(
        &self,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> std::result::Result<Vec<TimelineSession>, Box<dyn std::error::Error>> {
        if start_time_ms >= end_time_ms {
            return Ok(Vec::new());
        }

        // `r.id` is qualified because the joined `categories` table has an
        // `id` too; COALESCE keeps a hand-written id-less row from breaking
        // the whole query (the UI keys rows by id).
        let sql = "SELECT \
            COALESCE(r.id, 0) AS id, \
            GREATEST(epoch_ms(start_time), ?) AS start_ms, \
            LEAST(epoch_ms(end_time), ?) AS end_ms, \
            app_name, title, \
            COALESCE(is_idle, FALSE) AS is_idle, \
            COALESCE(c.name, 'Uncategorized') AS category \
            FROM activityRecords r \
            LEFT JOIN categories c ON r.category_id = c.id \
            WHERE epoch_ms(start_time) < ? AND epoch_ms(end_time) > ? \
              AND LEAST(epoch_ms(end_time), ?) > GREATEST(epoch_ms(start_time), ?) \
            ORDER BY start_ms ASC, end_ms ASC";

        let mut stmt = self.conn.prepare(sql)?;
        let mut rows = stmt.query(duckdb::params![
            start_time_ms,
            end_time_ms,
            end_time_ms,
            start_time_ms,
            end_time_ms,
            start_time_ms
        ])?;

        let mut sessions = Vec::new();
        while let Some(row) = rows.next()? {
            sessions.push(TimelineSession {
                id: row.get(0)?,
                start_ms: row.get(1)?,
                end_ms: row.get(2)?,
                app_name: row.get(3)?,
                title: row.get(4)?,
                is_idle: row.get(5)?,
                category: row.get(6)?,
            });
        }

        Ok(sessions)
    }
}
