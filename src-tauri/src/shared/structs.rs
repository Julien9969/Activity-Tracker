use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEntry {
    pub start_time: DateTime<Utc>,
    pub end_time: DateTime<Utc>,
    pub title: String,
    pub process_path: PathBuf,
    pub app_name: String,
    pub is_idle: bool,
    pub is_audio_playing: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IconEntry {
    pub process_path: String,
    pub icon_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupedEntry {
    pub name: String,
    pub total_ms: i64,
}

/// Everything the dashboard needs for one time range (roadmap item 23):
/// the total/active/idle split of **all recorded time** (`active + idle ==
/// total`, an exact partition — the idle half includes rows that were idle
/// but had audio playing), the total of the previous period of the same
/// length for comparison, and the top apps and categories by **tracked**
/// time — the [`GroupedEntry`] lists use the same predicate as
/// `get_grouped_data` (idle rows without audio excluded), so they match the
/// app-usage chart exactly. Rows without a category appear under the name
/// "Uncategorized" in `top_categories`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DashboardSummary {
    pub total_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
    pub prev_total_ms: i64,
    pub top_apps: Vec<GroupedEntry>,
    pub top_categories: Vec<GroupedEntry>,
}

/// One recorded session clipped to the queried window (roadmap item 24):
/// what the timeline page renders as a block. `id` is the row's primary key
/// (0 when a hand-written row has no id), so the UI can key rows
/// unambiguously even when two sessions are identical. `start_ms`/`end_ms`
/// are the clipped bounds in epoch ms (half-open `[start, end)`), so a
/// session spanning a window boundary shows only its part inside the window.
/// Idle rows are included — the timeline styles them apart rather than
/// hiding them; a NULL `is_idle` flag (possible outside the app's write
/// path) counts as active, matching the dashboard partition. `category` is
/// the row's category name, or `"Uncategorized"` when none is set.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineSession {
    pub id: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub app_name: String,
    pub title: String,
    pub is_idle: bool,
    pub category: String,
}

/// One calendar day's recorded total (roadmap item 25), for the dashboard's
/// per-day calendar. `day_start_ms` is the local midnight the day begins
/// at — computed by the caller from *local* day boundaries and passed
/// straight through, exactly like the timeline windows — and `total_ms` is
/// every recorded row clipped to `[day_start_ms, next window boundary)`,
/// idle rows included, matching the dashboard's "today total" definition.
/// Days without activity come back with `total_ms == 0`, so the UI can
/// render a complete month from one list.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyTotal {
    pub day_start_ms: i64,
    pub total_ms: i64,
}

/// The one-page weekly report (roadmap item 30): the total/active/idle
/// split of **all recorded time** over a Monday-first week window, the
/// total of the previous week of the same length for comparison, the
/// per-day totals of the window, and the top apps and categories by
/// **tracked** time. It is composed entirely from the same primitives as
/// the dashboard (`time_split`, `get_daily_totals`, `get_grouped_entry`,
/// `category_breakdown`), so its numbers can never drift from the rest of
/// the app. The week window is handed in as local midnights by the caller,
/// like every other calendar-aware query — the backend never derives
/// calendar days.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WeeklyReport {
    /// One [`DailyTotal`] per day of the week, Monday first, zero for days
    /// without activity — the same "all recorded time" definition as the
    /// calendar card.
    pub days: Vec<DailyTotal>,
    pub total_ms: i64,
    pub active_ms: i64,
    pub idle_ms: i64,
    /// The previous week's total (`[start - span, start)`), the same
    /// comparison the dashboard draws against yesterday.
    pub prev_total_ms: i64,
    /// Tracked time per app, biggest first — the `get_grouped_entry`
    /// predicate (idle rows without audio excluded).
    pub top_apps: Vec<GroupedEntry>,
    /// Tracked time per category, biggest first, uncategorised rows under
    /// "Uncategorized" — the `category_breakdown` predicate.
    pub top_categories: Vec<GroupedEntry>,
}

/// One tracked session for the trends page (roadmap item 27): a session
/// that *starts* inside the queried window, is tracked
/// (`is_idle = 0 OR is_audio_playing = 1`, the predicate the dashboard
/// and the category breakdown use) and has a recorded end time. Whole
/// sessions, never clipped: `start_ms` is the real start in epoch
/// milliseconds and `duration_ms` the full length. The frontend buckets
/// these by local hour and day of week with the machine's clock — DST
/// correct by construction — extending the principle that the backend
/// never derives calendar boundaries to hours and weekdays.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendSession {
    pub app_name: String,
    pub title: String,
    pub start_ms: i64,
    pub duration_ms: i64,
}

/// A user-visible category with a display colour (roadmap item 16) and a
/// productivity level (roadmap item 18). Categories are seeded with sensible
/// defaults on a fresh database and managed through CRUD commands; `color`
/// is a `#rrggbb` string the UI can use directly. Activity rows link to a
/// category through `activityRecords.category_id` (roadmap item 17).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Category {
    pub id: i64,
    pub name: String,
    pub color: String,
    /// One of [`PRODUCTIVITY_LEVELS`] (roadmap item 18); a document that
    /// predates the field falls back to `"neutral"`.
    #[serde(default = "default_productivity_level")]
    pub productivity_level: String,
}

/// The only allowed `Category::productivity_level` values (roadmap item
/// 18): plain lowercase strings, validated before any write.
pub const PRODUCTIVITY_LEVELS: [&str; 3] = ["productive", "neutral", "distracting"];

/// `"neutral"` — the honest default for a category whose productivity
/// nobody has judged yet (also what migration v5 backfills).
fn default_productivity_level() -> String {
    "neutral".to_string()
}

/// The newest **collector-recorded** activity together with its category's
/// name and productivity level (roadmap item 36). The focus page polls this
/// while a session runs and warns when the app in front of the user belongs
/// to a `"distracting"` category. `category_name` and `productivity_level`
/// are `None` when the row has no category — no judgement has been made, so
/// the warning must not fire. Manual rows (roadmap item 20) are excluded:
/// they are not what is on screen right now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CurrentActivity {
    pub app_name: String,
    pub is_idle: bool,
    pub category_name: Option<String>,
    pub productivity_level: Option<String>,
}

/// One automatic-categorization rule (roadmap item 17). The three pattern
/// fields are case-insensitive substring matches against the entry's app
/// name, process path and window title; a blank pattern does not constrain
/// that field. A rule matches when every non-blank pattern matches, and
/// the **lowest** `priority` number wins (ties broken by lower `id`), so
/// `priority` behaves like a rank: 1 is checked first. Rules are ordered
/// by `(priority, id)` everywhere they are read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategorizationRule {
    pub id: i64,
    pub priority: i32,
    pub app_pattern: String,
    pub process_pattern: String,
    pub title_pattern: String,
    pub category_id: i64,
}

/// A daily or weekly time goal (roadmap item 32). `kind` is one of
/// [`GOAL_KINDS`] — `"min"` (spend at least this much) or `"max"` (spend
/// at most this much) — `period` is one of [`GOAL_PERIODS`], and the scope
/// selects what the goal counts time for: `scope_type` is one of
/// [`GOAL_SCOPE_TYPES`]. With `"app"`, `scope_value` is the exact app name
/// (trimmed); with `"category"`, it is the category id in decimal text —
/// ids survive renames, names do not. `target_minutes` is the goal size in
/// minutes and is always positive. One goal per `(kind, scope_type,
/// scope_value, period)` tuple.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Goal {
    pub id: i64,
    pub kind: String,
    pub scope_type: String,
    pub scope_value: String,
    pub period: String,
    pub target_minutes: i64,
}

/// The only allowed `Goal::kind` values (roadmap item 32): a floor to
/// reach or a ceiling not to exceed.
pub const GOAL_KINDS: [&str; 2] = ["min", "max"];

/// The only allowed `Goal::period` values (roadmap item 32): counted per
/// calendar day or per week.
pub const GOAL_PERIODS: [&str; 2] = ["day", "week"];

/// The only allowed `Goal::scope_type` values (roadmap item 32): the goal
/// counts time for one app (by name) or one category (by id).
pub const GOAL_SCOPE_TYPES: [&str; 2] = ["app", "category"];

/// How far a goal has come in its current period (roadmap item 33).
/// `current_ms` is the tracked time in the goal's scope within the period,
/// in milliseconds — the unit every aggregate in this crate uses — clipped
/// to `[period start, period end)`. `reached` is
/// `current_ms >= target_minutes * 60_000`: for a `"min"` goal that means
/// the target is met, for a `"max"` goal the limit has been hit. Percentages
/// are deliberately not computed here — the UI derives them from these two
/// numbers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalProgress {
    pub goal: Goal,
    pub current_ms: i64,
    pub reached: bool,
}

/// One day of a goal's history (roadmap item 33): the tracked ms in the
/// goal's scope within `[day_start_ms, day_start_ms + 86_400_000)`. Always
/// per-day, for both goal kinds — a weekly goal's history is the daily
/// contributions that add up to its week. Points come back in the order of
/// the `day_starts` the caller passed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalHistoryPoint {
    pub day_start_ms: i64,
    pub total_ms: i64,
}

/// A goal's current streak (roadmap item 33): how many consecutive periods
/// ending at the queried moment count — the target met for a `"min"` goal,
/// the limit not reached for a `"max"` goal. An in-progress period that has
/// not counted yet neither adds to nor breaks the streak (grace: the day is
/// not over); a completed period that did not count breaks it, and the
/// streak restarts from 0. The walk back stops at the goal's creation, so
/// pre-creation history never inflates a `"max"` goal's streak.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalStreak {
    pub goal_id: i64,
    pub current_streak: i64,
}

/// A project entries and categories can be grouped under (roadmap item 19).
/// Projects are plain user-created containers: no colour, no defaults —
/// the user decides what a project means. Linking is many-to-many through
/// the `entry_projects` / `category_projects` tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: i64,
    pub name: String,
}

/// A tag entries and categories can be labelled with (roadmap item 19).
/// Like projects, tags are plain user-created names; linking is
/// many-to-many through `entry_tags` / `category_tags`. Filtering entries
/// by tag reads through the same link tables.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: i64,
    pub name: String,
}

/// Application settings, persisted as a single JSON document in the
/// `app_settings` table (roadmap item 6). `#[serde(default)]` on the struct
/// means a document saved by an older version that lacks a field falls back
/// to its default — future settings need no migration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// Whether the collector records the focused window's activity. When
    /// off, the collector skips every tick instead of writing rows.
    pub active_window_tracking: bool,
    /// Seconds without input after which the user counts as idle; the
    /// collector reads it every tick (roadmap item 7).
    pub idle_timeout_seconds: u64,
    /// Apps excluded from tracking (roadmap item 10): a sample whose app
    /// name, process file stem or process file name matches one of these
    /// (case-insensitive) is never recorded.
    pub excluded_apps: Vec<String>,
    /// Window-title patterns excluded from tracking (roadmap item 10): a
    /// sample whose title *contains* one of these (case-insensitive
    /// substring) is never recorded. Blank patterns are ignored.
    pub excluded_title_patterns: Vec<String>,
    /// Whether new session rows store the window title (roadmap item 11).
    /// Off, only the app name is recorded — the title column stays empty.
    /// On by default so existing behaviour is unchanged.
    pub record_window_titles: bool,
    /// When on, audio playback or a fullscreen window makes a tick that is
    /// idle by time still count as active (videos, calls) — roadmap item 8.
    /// Off by default, so existing behaviour is unchanged until the user
    /// opts in.
    pub fullscreen_and_audio_count_as_active: bool,
    /// Data retention in days (roadmap item 13): rows whose session **ended**
    /// more than this many days ago are purged when the app starts and when
    /// settings are saved. `0` keeps everything forever — the default, so old
    /// settings documents fall back to no purging with no migration.
    pub retention_days: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active_window_tracking: true,
            idle_timeout_seconds: 300,
            excluded_apps: Vec::new(),
            excluded_title_patterns: Vec::new(),
            record_window_titles: true,
            fullscreen_and_audio_count_as_active: false,
            retention_days: 0,
        }
    }
}

impl fmt::Display for ActivityEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ActivityEntry {{ start_time: {}, end_time: {}, title: {}, process_path: {}, app_name: {}, is_idle: {}, is_audio_playing: {} }}",
            self.start_time,
            self.end_time,
            self.title,
            self.process_path.display(),
            self.app_name,
            self.is_idle,
            self.is_audio_playing
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The no-migration guarantee (items 6, 8, 10, 11): a document saved by
    /// an older version — missing any newer field — falls back to the
    /// defaults on deserialization instead of failing to load.
    #[test]
    fn an_older_document_missing_new_fields_falls_back_to_defaults() {
        let settings: Settings =
            serde_json::from_str(r#"{"activeWindowTracking": false}"#).unwrap();
        assert!(!settings.active_window_tracking);
        assert_eq!(settings.idle_timeout_seconds, 300);
        assert!(settings.excluded_apps.is_empty());
        assert!(settings.excluded_title_patterns.is_empty());
        assert!(settings.record_window_titles);
        assert!(!settings.fullscreen_and_audio_count_as_active);
        assert_eq!(settings.retention_days, 0);
    }
}
