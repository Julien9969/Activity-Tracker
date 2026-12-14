//! Per-app and per-category detail queries (roadmap item 28).
//!
//! Both detail pages ask for the same thing the trends page asks for —
//! the *whole tracked sessions* whose start falls inside the window —
//! narrowed to one app or one category. The shape is therefore identical
//! to [`super::Database::get_trends_sessions`] down to the ordering, the
//! timezone-free predicate and the tracked-time definition (a NULL
//! `is_idle` flag matches neither side and is excluded, like everywhere
//! else with the raw predicate; see [`super::trends`]). The client
//! buckets the sessions by local day, picks the top window titles or
//! top apps, and never receives clipped data: a session that starts
//! inside the window keeps its full duration and is attributed whole to
//! its start day.
//!
//! A category detail asks for rows whose `category_id` *equals* the
//! requested id, so NULL-category rows ("Uncategorized" on the
//! dashboard) never leak into a real category's page, and no other
//! category's rows leak in either.

use super::Database;
use crate::shared::structs::TrendSession;

/// The shared session query: whole tracked sessions starting in
/// `[start_time_ms, end_time_ms)`, ordered by `(start_time, id)` so a
/// stable client-side sort is deterministic (same contract as
/// [`super::Database::get_trends_sessions`]). `extra_filter` is a fixed
/// SQL fragment with its own `?3` placeholder — the per-app or
/// per-category condition, never user input in the SQL text.
fn sessions_sql(extra_filter: &str) -> String {
    format!(
        "SELECT app_name, title,
                epoch_ms(start_time) AS start_ms,
                epoch_ms(end_time) - epoch_ms(start_time) AS duration_ms
         FROM activityRecords
         WHERE (is_idle = 0 OR is_audio_playing = 1)
           AND end_time IS NOT NULL
           AND epoch_ms(start_time) >= ?1
           AND epoch_ms(start_time) < ?2
           AND {extra_filter}
         ORDER BY start_time, id"
    )
}

/// Collects every row of a prepared session query into `TrendSession`s.
fn collect_sessions(
    mut rows: duckdb::Rows<'_>,
) -> std::result::Result<Vec<TrendSession>, Box<dyn std::error::Error>> {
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

impl Database {
    /// The whole tracked sessions of **one app** starting in
    /// `[start_time_ms, end_time_ms)` (roadmap item 28). An empty or
    /// inverted window matches nothing; the app name is bound as a
    /// parameter and compared exactly — it never reaches the SQL text.
    pub fn get_app_sessions(
        &self,
        app_name: &str,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> std::result::Result<Vec<TrendSession>, Box<dyn std::error::Error>> {
        let sql = sessions_sql("app_name = ?3");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query(duckdb::params![start_time_ms, end_time_ms, app_name])?;
        collect_sessions(rows)
    }

    /// The whole tracked sessions of **one category** (by id) starting in
    /// `[start_time_ms, end_time_ms)` (roadmap item 28). Rows without any
    /// category (`category_id IS NULL`) never match an id, so
    /// "Uncategorized" time stays out of every real category's page.
    pub fn get_category_sessions(
        &self,
        category_id: i64,
        start_time_ms: i64,
        end_time_ms: i64,
    ) -> std::result::Result<Vec<TrendSession>, Box<dyn std::error::Error>> {
        let sql = sessions_sql("category_id = ?3");
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query(duckdb::params![start_time_ms, end_time_ms, category_id])?;
        collect_sessions(rows)
    }
}
