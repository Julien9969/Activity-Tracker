//! Calendar queries (per-day recorded totals).
//!
//! Roadmap item 25: the dashboard's calendar card shows one total per day
//! of the current month. Like every other aggregation, the backend never
//! derives calendar days itself — the caller computes the local midnights
//! of each day and the exclusive end of the last one, and this module only
//! clips sessions to the windows it is handed.

use super::Database;
use crate::shared::structs::DailyTotal;

impl Database {
    /// Total recorded time per day for the windows `[day_starts[i],
    /// day_starts[i + 1])`, the last one ending at `end_ms`.
    ///
    /// One parameterized query answers the whole month: a `VALUES` list of
    /// `(day_start, day_end)` pairs LEFT JOINed to the activity rows that
    /// overlap each window, so **every** requested day appears — days
    /// without activity come back with `total_ms == 0` instead of being
    /// missing. Sessions are clipped with the same LEAST/GREATEST pattern
    /// as the other aggregates, and the join condition keeps only strictly
    /// positive overlaps, so a session straddling midnight contributes its
    /// part to each day it touches and boundary-touching rows drop out.
    ///
    /// The total counts **all** recorded time, idle rows included — the
    /// same definition as the dashboard's "today total" (`time_split`),
    /// so the calendar never disagrees with the tile above it. A NULL
    /// `is_idle` flag counts in the total too (it is recorded time either
    /// way).
    ///
    /// `day_starts` is expected to be non-empty, ascending and unique, and
    /// `end_ms` must be after its last element. The function validates the
    /// two points it can see: an empty `day_starts` list is the tolerated
    /// degenerate input and yields an empty result, and a non-increasing
    /// `end_ms` fails loudly. Ascending order and uniqueness are the
    /// caller's responsibility — the only caller (`monthWindowMs`) builds
    /// them from consecutive local midnights, so they hold by construction.
    pub fn get_daily_totals(
        &self,
        day_starts: &[i64],
        end_ms: i64,
    ) -> std::result::Result<Vec<DailyTotal>, Box<dyn std::error::Error>> {
        if day_starts.is_empty() {
            return Ok(Vec::new());
        }
        let last_start = *day_starts.last().expect("day_starts checked non-empty");
        if end_ms <= last_start {
            return Err(
                format!("end_ms {end_ms} must be after the last day start {last_start}").into(),
            );
        }

        // Each window pair gets its own two placeholders; the end of window
        // i is the start of window i + 1 (the last end is `end_ms`).
        let mut pairs = String::new();
        let mut params_vec: Vec<i64> = Vec::with_capacity(day_starts.len() * 2);
        for (i, start) in day_starts.iter().enumerate() {
            if i > 0 {
                pairs.push_str(", ");
            }
            pairs.push_str("(?, ?)");
            params_vec.push(*start);
            params_vec.push(if i + 1 < day_starts.len() {
                day_starts[i + 1]
            } else {
                end_ms
            });
        }

        // The CASE arm is load-bearing: DuckDB's LEAST/GREATEST *skip*
        // NULLs, so an unmatched LEFT JOIN row would otherwise clip to
        // `[day_start, day_end)` and charge the whole day window to it.
        // `r.end_time` is NULL exactly when the join found no row (every
        // real row has an end), so it doubles as the "row absent" test.
        let sql = format!(
            "SELECT w.day_start_ms, \
                COALESCE(SUM(CASE WHEN r.end_time IS NULL THEN 0 \
                    ELSE LEAST(epoch_ms(r.end_time), w.day_end_ms) \
                        - GREATEST(epoch_ms(r.start_time), w.day_start_ms) \
                    END), 0) AS total_ms \
            FROM (VALUES {pairs}) AS w(day_start_ms, day_end_ms) \
            LEFT JOIN activityRecords r \
                ON epoch_ms(r.start_time) < w.day_end_ms \
                AND epoch_ms(r.end_time) > w.day_start_ms \
            GROUP BY w.day_start_ms \
            ORDER BY w.day_start_ms"
        );

        let mut stmt = self.conn.prepare(&sql)?;
        // A dynamically sized parameter list: `params!` needs a static
        // arity, so the pairs are bound through `params_from_iter`.
        let mut rows = stmt.query(duckdb::params_from_iter(params_vec.iter()))?;

        let mut totals = Vec::new();
        while let Some(row) = rows.next()? {
            totals.push(DailyTotal {
                day_start_ms: row.get(0)?,
                total_ms: row.get(1)?,
            });
        }

        Ok(totals)
    }
}
