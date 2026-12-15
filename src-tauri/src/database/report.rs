//! Weekly report aggregation (roadmap item 30): one call that assembles
//! the whole report page from primitives that are each tested on their own
//! — per-day totals ([`super::Database::get_daily_totals`]), the
//! total/active/idle split of all recorded time (`time_split`), and the
//! tracked-time top lists (`get_grouped_entry`, `category_breakdown`).
//!
//! The week window is handed in exactly like the calendar's: the caller
//! computes the local midnights of the seven days (Monday first) and the
//! exclusive end, and this module only clips sessions to the windows it
//! is given. The previous week for the comparison tile is derived here as
//! `[start - span, start)` — the same rule the dashboard uses for the
//! previous period, applied to the whole week instead of the elapsed part
//! of today.

use super::Database;
use crate::shared::structs::WeeklyReport;

impl Database {
    /// The weekly report for the window `[day_starts[0], end_ms)`, with
    /// one [`crate::shared::structs::DailyTotal`] per day of the week
    /// (roadmap item 30).
    ///
    /// Validation mirrors [`Self::get_daily_totals`]: an empty `day_starts`
    /// list is the tolerated degenerate input and yields a zeroed report
    /// with no days, while a non-increasing `end_ms` fails loudly.
    /// Ascending order and uniqueness of the day starts remain the
    /// caller's responsibility — the only caller builds them from
    /// consecutive local midnights, so they hold by construction.
    ///
    /// The split counts **all recorded time** (`active + idle == total`,
    /// NULL `is_idle` counted active, exactly like `time_split`), while
    /// `top_apps` and `top_categories` use the tracked-time predicate of
    /// the dashboard's lists, so the report never disagrees with the rest
    /// of the app about the same window.
    pub fn get_weekly_report(
        &self,
        day_starts: &[i64],
        end_ms: i64,
    ) -> std::result::Result<WeeklyReport, Box<dyn std::error::Error>> {
        if day_starts.is_empty() {
            return Ok(WeeklyReport {
                days: Vec::new(),
                total_ms: 0,
                active_ms: 0,
                idle_ms: 0,
                prev_total_ms: 0,
                top_apps: Vec::new(),
                top_categories: Vec::new(),
            });
        }
        let last_start = *day_starts.last().expect("day_starts checked non-empty");
        if end_ms <= last_start {
            return Err(
                format!("end_ms {end_ms} must be after the last day start {last_start}").into(),
            );
        }

        let days = self.get_daily_totals(day_starts, end_ms)?;

        let start = day_starts[0];
        let (total_ms, active_ms, idle_ms) = self.time_split(start, end_ms)?;
        let span = end_ms - start;
        let (prev_total_ms, _, _) = self.time_split(start - span, start)?;

        let top_apps = self.get_grouped_entry("app_name", start, end_ms)?;
        let top_categories = self.category_breakdown(start, end_ms)?;

        Ok(WeeklyReport {
            days,
            total_ms,
            active_ms,
            idle_ms,
            prev_total_ms,
            top_apps,
            top_categories,
        })
    }
}
