use crate::database::{Database, DbState};
use crate::shared::structs::{ActivityEntry, Goal, GoalProgress, Settings};
use active_win_pos_rs::{get_active_window, ActiveWindow};
use chrono::{DateTime, Datelike, Local, NaiveDate, TimeDelta, TimeZone, Timelike, Utc};
use std::path::PathBuf;
use system_idle_time::get_idle_time;
use tokio::time::{interval, Duration};
use tracing::{debug, error, info, trace};

use tauri::{AppHandle, Emitter, EventTarget, Manager};
use tauri_plugin_notification::NotificationExt;

use super::audio::get_audio_playing_apps;
use super::fullscreen::is_active_window_fullscreen;
use super::pause::PauseState;

/// Whether a freshly sampled state continues the latest session: the same app
/// in the same idle/audio state. When any of the three changes the collector
/// closes the current session and starts a new row, so consecutive samples of
/// the same state collapse into a single session row.
pub(crate) fn should_extend_session(
    latest: &ActivityEntry,
    app_name: &str,
    is_idle: bool,
    is_audio_playing: bool,
) -> bool {
    latest.app_name == app_name
        && latest.is_idle == is_idle
        && latest.is_audio_playing == is_audio_playing
}

/// Largest gap between two samples that still counts as one continuous
/// session. The collector samples every 5 s, so this tolerates a few skipped
/// ticks (errors, heavy load); anything larger means the machine slept,
/// hibernated, was locked for a long time, or the app was closed — the time
/// across such a gap is not recorded activity and must not be counted
/// (phantom time). Splitting sessions at a gap is cheap — aggregations sum
/// durations regardless of session boundaries — while phantom time is not,
/// hence the tight tolerance.
const SESSION_GAP_TOLERANCE: TimeDelta = TimeDelta::seconds(15);

/// Whether a new sample is close enough in time to the previous session's end
/// to continue it instead of starting a new session.
///
/// - A forward gap larger than `tolerance` (sleep, hibernate, shutdown, crash,
///   long lock) is **not** continuous: the caller must start a new session
///   (see [`next_session_start`]) and leave the old row's `end_time`
///   untouched, so the gap counts for nothing.
/// - Gaps within tolerance (including zero and backwards steps) are
///   continuous; the caller extends via [`next_session_end`], which never
///   moves the recorded end backwards on a clock correction.
fn is_time_continuous(
    previous_end: DateTime<Utc>,
    now: DateTime<Utc>,
    tolerance: TimeDelta,
) -> bool {
    now - previous_end <= tolerance
}

/// Smallest step by which a new session's start is pushed past the previous
/// session's end when the clock is at or behind it. Keeps `start_time`
/// strictly ordered across rows, so no two rows can ever tie on it.
const MIN_SESSION_STEP: TimeDelta = TimeDelta::milliseconds(1);

/// Start time for a new session row, given the previous session's end (if
/// any) — the pure overlap decision, kept free of DB and clock access so it
/// is unit-testable:
///
/// - No previous session: the start is `now`.
/// - `now` after the previous end (the normal case, including a large
///   sleep/lock/shutdown gap): the start is `now`, so the gap itself counts
///   for nothing.
/// - `now` at or before the previous end (backwards clock step, NTP
///   correction): the start is pushed to `previous_end + MIN_SESSION_STEP`.
///   Clamping to exactly `previous_end` would be wrong: repeated inserts
///   while the clock is behind would all tie on the same `start_time`, and
///   `update_latest_entry` matches by `MAX(start_time)` — ties would let one
///   update overwrite several rows and make `get_latest_entry` arbitrary.
///   The cost is a sub-millisecond shift plus an under-count of the real
///   activity during the catch-up window (never phantom time).
fn next_session_start(now: DateTime<Utc>, previous_end: Option<DateTime<Utc>>) -> DateTime<Utc> {
    match previous_end {
        Some(previous_end) => now.max(previous_end + MIN_SESSION_STEP),
        None => now,
    }
}

/// End time for an extended session — the pure clock-skew clamp: `now`, or
/// the recorded end when the clock stepped backwards, so extending can never
/// produce `end_time < start_time` or move a row's end backwards.
fn next_session_end(now: DateTime<Utc>, current_end: DateTime<Utc>) -> DateTime<Utc> {
    now.max(current_end)
}

pub fn send_status(app: &AppHandle, status_update: ActivityEntry) {
    app.emit_filter("status-update", status_update, |target| match target {
        EventTarget::WebviewWindow { label } => label == "main",
        _ => false,
    })
    .unwrap();
}

/// The persistence operations one collector tick needs. `Database` implements
/// this; tests inject stores that fail on demand to prove a bad tick
/// degrades gracefully instead of killing the loop.
pub(crate) trait ActivityStore {
    /// The persisted settings, read on every tick so a toggle takes effect
    /// within one tick instead of requiring a restart.
    fn settings(&self) -> std::result::Result<Settings, Box<dyn std::error::Error>>;
    fn latest_entry(&self) -> duckdb::Result<Option<ActivityEntry>>;
    fn store_entry(&self, entry: &ActivityEntry) -> duckdb::Result<()>;
    fn extend_latest_entry(&self, entry: &ActivityEntry) -> duckdb::Result<usize>;
}

impl ActivityStore for Database {
    fn settings(&self) -> std::result::Result<Settings, Box<dyn std::error::Error>> {
        Database::get_settings(self)
    }
    fn latest_entry(&self) -> duckdb::Result<Option<ActivityEntry>> {
        Database::get_latest_entry(self)
    }
    fn store_entry(&self, entry: &ActivityEntry) -> duckdb::Result<()> {
        Database::insert_activity_entry(self, entry)
    }
    fn extend_latest_entry(&self, entry: &ActivityEntry) -> duckdb::Result<usize> {
        Database::update_latest_entry(self, entry)
    }
}

/// One environment sample: what the collector observed this tick.
pub(crate) struct Sample {
    pub app_name: String,
    pub title: String,
    pub process_path: PathBuf,
    pub is_idle: bool,
    pub is_audio_playing: bool,
    pub is_fullscreen: bool,
}

/// Read the current environment (active window, idle state, audio,
/// fullscreen) using the configured idle threshold (roadmap item 7 — no
/// literal lives here). Returns `None` — after logging the reason — when
/// idle state or window info is unavailable, so the loop simply skips this
/// tick; an audio-session query or a fullscreen-detection failure degrades
/// to "no signal" instead of skipping the tick.
fn sample_environment(idle_threshold_secs: u64) -> Option<Sample> {
    let is_idle = is_user_idle(idle_threshold_secs)?;
    let window_infos = get_active_window_infos()?;
    // Fullscreen detection reuses the very window this sample just read —
    // no second foreground-window call, so there is no window-switch race
    // between the two observations.
    let is_fullscreen = is_active_window_fullscreen(&window_infos);
    let audio_playing_apps = get_audio_playing_apps();

    let is_audio_playing = audio_playing_apps.contains(
        &window_infos
            .process_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
    );
    debug!(
        "Audio playing {} : {:?}",
        audio_playing_apps.len(),
        audio_playing_apps
    );

    Some(Sample {
        app_name: window_infos.app_name,
        title: window_infos.title,
        process_path: window_infos.process_path,
        is_idle,
        is_audio_playing,
        is_fullscreen,
    })
}

/// The persistence step of one collector tick, with the store and clock
/// injected so it is unit-testable with failure injection. The settings are
/// read first — tracking disabled skips the tick before any row is touched —
/// then the latest-entry DB read, and `now` is taken afterwards so the gap
/// check includes any read latency (larger gap → new session, never phantom
/// time).
///
/// Returns `Some(entry)` when the sample was persisted (the caller should
/// emit it) and `None` when tracking is disabled, the sample matches an
/// exclusion, or any DB operation failed.
/// Failures are logged and swallowed: a failing settings read, entry read,
/// insert or update never kills the collector loop — the next tick simply
/// tries again, and nothing is emitted that was not actually persisted.
pub(crate) fn collect_tick(
    store: &impl ActivityStore,
    sample: &Sample,
    now: impl FnOnce() -> DateTime<Utc>,
) -> Option<ActivityEntry> {
    // Settings gate first: with tracking off the tick is a no-op, and a
    // settings failure degrades exactly like any other DB failure.
    let settings = match store.settings() {
        Ok(settings) => settings,
        Err(e) => {
            error!("Error reading settings: {}", e);
            return None;
        }
    };
    if !settings.active_window_tracking {
        debug!("Active window tracking is disabled; skipping tick");
        return None;
    }

    // Exclusions (roadmap item 10): an excluded app or a matching title
    // pattern means this tick writes nothing at all — it neither inserts a
    // row nor extends the open session — and emits nothing.
    if is_excluded(sample, &settings) {
        debug!("Sample matches an exclusion; skipping tick");
        return None;
    }

    // Combine the time-based idle signal with the audio/fullscreen signals
    // per the persisted settings (roadmap item 8). The combined value is
    // what extends or splits sessions and what gets written to the row, so
    // the persisted `is_idle` already reflects the media rule.
    let is_idle = !counts_as_active(
        sample.is_idle,
        sample.is_audio_playing,
        sample.is_fullscreen,
        settings.fullscreen_and_audio_count_as_active,
    );

    let latest = match store.latest_entry() {
        Ok(latest) => latest,
        Err(e) => {
            error!("Error getting latest entry: {}", e);
            return None;
        }
    };
    // One timestamp per tick, taken after the DB read so the gap check
    // includes any read latency (larger gap → new session, never phantom
    // time). The gap check and both written times derive from it.
    let now = now();
    match latest {
        Some(mut entry)
            if should_extend_session(
                &entry,
                &sample.app_name,
                is_idle,
                sample.is_audio_playing,
            ) && is_time_continuous(entry.end_time, now, SESSION_GAP_TOLERANCE) =>
        {
            entry.end_time = next_session_end(now, entry.end_time);
            match store.extend_latest_entry(&entry) {
                Ok(0) => {
                    // The row to extend vanished between the read and the
                    // update — only possible with a second DB writer. It
                    // persisted nothing, so nothing may be emitted.
                    error!("Updating latest entry matched no rows; not persisted");
                    None
                }
                Ok(_) => {
                    info!("Updated latest entry: {}", entry);
                    Some(entry)
                }
                Err(e) => {
                    error!("Error updating latest entry: {}", e);
                    None
                }
            }
        }
        previous => {
            // New session: first sample ever, state change, or a gap too
            // large to be one continuous activity (sleep, hibernate,
            // shutdown, crash, long lock) — the gap counts for nothing.
            // `next_session_start` guarantees the new row starts strictly
            // after the previous one's end: no overlap, and no ties on
            // `start_time` (which `update_latest_entry` keys on) even when
            // the clock steps backwards.
            let start_time = next_session_start(now, previous.map(|entry| entry.end_time));
            // Roadmap item 11: with `record_window_titles` off only the app
            // name is recorded — the new row's title stays empty. Existing
            // rows are never rewritten (the extend path does not touch the
            // title), so the setting only affects sessions started after it
            // was turned off.
            let title = if settings.record_window_titles {
                sample.title.clone()
            } else {
                String::new()
            };
            let entry = ActivityEntry {
                start_time,
                end_time: start_time,
                title,
                process_path: sample.process_path.clone(),
                app_name: sample.app_name.clone(),
                is_idle,
                is_audio_playing: sample.is_audio_playing,
            };
            if let Err(e) = store.store_entry(&entry) {
                error!("Error inserting activity entry: {}", e);
                return None;
            }
            info!("Inserted new entry: {}", entry);
            Some(entry)
        }
    }
}

// ---------------------------------------------------------------------
// Goal notifications (roadmap item 34)
// ---------------------------------------------------------------------

/// A goal notification due on this tick: the reached progress plus the
/// period anchor the dedup claim records and the display name resolved
/// for the toast body.
pub(crate) struct DueNotification {
    pub goal: Goal,
    pub current_ms: i64,
    pub period_start_ms: i64,
    pub scope_display: String,
}

/// The local-calendar anchors of `now`: the ms epoch of today's local
/// midnight and of this week's Monday local midnight — the same
/// Monday-first calendar the client-side goal windows use.
///
/// This is the documented exception to the client-owns-calendar decision
/// (DECISIONS.md, item 33): a notification must reach the user even when
/// the webview is hidden or throttled (Chromium hides timers; the app
/// hides to the tray on close), so the collector — the only component
/// that runs regardless of window state — computes the anchors itself.
/// Both sides resolve to local midnight, so they agree except at DST
/// boundaries, where both are DST-approximate by design (the goal
/// windows themselves are fixed-length steps).
pub(crate) fn local_calendar_anchors(now: DateTime<Local>) -> (i64, i64) {
    let date = now.date_naive();
    let day_start_ms = local_midnight_ms(date);
    let monday = date - TimeDelta::days(i64::from(date.weekday().num_days_from_monday()));
    let week_start_ms = local_midnight_ms(monday);
    (day_start_ms, week_start_ms)
}

/// The ms epoch of local midnight on `date` — total (never panics on real
/// zone data) and DST-robust:
///
/// - `Single`/`Ambiguous` resolve directly; `earliest()` picks the first
///   occurrence when a DST fall-back repeats midnight.
/// - `None` means the zone's clock skipped midnight entirely (a handful
///   of zones start DST at 00:00); the first instant of the day is then
///   an hour later, so that candidate is tried.
/// - The last resort — local midnight *and* 01:00 both nonexistent — has
///   no instance in any current zone; it falls back to the same date at
///   UTC midnight, a bounded anchor `get_goal_progress` accepts, so even
///   that shape degrades to a shifted window instead of a panic inside
///   the collector task.
fn local_midnight_ms(date: NaiveDate) -> i64 {
    let midnight = date.and_hms_opt(0, 0, 0).expect("00:00:00 is a valid time");
    for hour in [0i64, 1] {
        let candidate = midnight + TimeDelta::hours(hour);
        if let Some(start) = candidate.and_local_timezone(Local).earliest() {
            return start.timestamp_millis();
        }
    }
    Utc.with_ymd_and_hms(date.year(), date.month(), date.day(), 0, 0, 0)
        .single()
        .expect("UTC midnight always exists")
        .timestamp_millis()
}

/// The database operations the notification check needs. `Database`
/// implements it; tests inject stores that fail on demand, exactly like
/// [`ActivityStore`].
pub(crate) trait GoalNotificationStore {
    /// Progress of every goal against its current period — item 33's
    /// single definition of "how far the goal has come", anchors included.
    fn goal_progress(
        &self,
        day_start_ms: i64,
        week_start_ms: i64,
    ) -> std::result::Result<Vec<GoalProgress>, Box<dyn std::error::Error>>;
    /// Claims the `(goal, period)` notification; `true` when the claim is
    /// new (notify), `false` when it already existed (stay quiet).
    fn claim_goal_notification(&self, goal_id: i64, period_start_ms: i64) -> duckdb::Result<bool>;
    /// The name of the category behind a category-scoped goal, `None`
    /// when the category is gone.
    fn category_name(&self, id: i64) -> duckdb::Result<Option<String>>;
}

impl GoalNotificationStore for Database {
    fn goal_progress(
        &self,
        day_start_ms: i64,
        week_start_ms: i64,
    ) -> std::result::Result<Vec<GoalProgress>, Box<dyn std::error::Error>> {
        Database::get_goal_progress(self, day_start_ms, week_start_ms)
    }
    fn claim_goal_notification(&self, goal_id: i64, period_start_ms: i64) -> duckdb::Result<bool> {
        Database::claim_goal_notification(self, goal_id, period_start_ms)
    }
    fn category_name(&self, id: i64) -> duckdb::Result<Option<String>> {
        Database::category_name(self, id)
    }
}

/// Roadmap item 34: the goal notifications due on this tick. Every goal
/// whose current-period progress `reached` — item 33's trigger: target
/// met for `"min"`, limit hit for `"max"` — is claimed for its period,
/// and a **new** claim makes the goal due. The period anchor per goal:
/// week goals key on this week's Monday, day goals (and any unknown
/// period — the same reading [`Database::goal_period_window`] gives it)
/// on today.
///
/// A goal created already reached notifies on the first tick — `created_at`
/// deliberately plays no part: the goal applies to its period, and the
/// period's time may well predate the goal's creation (the user can log
/// time through the manual entry, which is exactly why this check runs
/// even with tracking disabled).
///
/// Failures degrade to a log line and an empty list — a broken
/// notification check must never cost a tracking tick. The clock is
/// injected so the calendar math is testable without waiting for
/// midnight.
pub(crate) fn check_goal_notifications(
    store: &impl GoalNotificationStore,
    now: impl FnOnce() -> DateTime<Local>,
) -> Vec<DueNotification> {
    let now = now();
    let (day_start_ms, week_start_ms) = local_calendar_anchors(now);
    let progress = match store.goal_progress(day_start_ms, week_start_ms) {
        Ok(progress) => progress,
        Err(e) => {
            error!("Error reading goal progress for notifications: {e}");
            return Vec::new();
        }
    };
    let mut due = Vec::new();
    for p in progress {
        if !p.reached {
            continue;
        }
        let period_start_ms = if p.goal.period == "week" {
            week_start_ms
        } else {
            day_start_ms
        };
        match store.claim_goal_notification(p.goal.id, period_start_ms) {
            Ok(true) => {
                let scope_display = scope_display_name(store, &p.goal);
                due.push(DueNotification {
                    goal: p.goal,
                    current_ms: p.current_ms,
                    period_start_ms,
                    scope_display,
                });
            }
            Ok(false) => {
                debug!(
                    "Goal {} already notified for period {period_start_ms}",
                    p.goal.id
                );
            }
            Err(e) => {
                error!(
                    "Error claiming goal notification for goal {}: {e}",
                    p.goal.id
                );
            }
        }
    }
    due
}

/// The display name of a goal's scope in notification text (roadmap
/// item 34): an app-scoped goal shows the app name as-is; a category-
/// scoped goal resolves its id to the category name, degrading to
/// `category {id}` when the id does not parse, the category is gone, or
/// the lookup fails — one bad label must not cost the notification.
fn scope_display_name(store: &impl GoalNotificationStore, goal: &Goal) -> String {
    if goal.scope_type != "category" {
        return goal.scope_value.clone();
    }
    let fallback = format!("category {}", goal.scope_value);
    let Ok(id) = goal.scope_value.parse::<i64>() else {
        return fallback;
    };
    match store.category_name(id) {
        Ok(Some(name)) => name,
        Ok(None) => fallback,
        Err(e) => {
            error!(
                "Error looking up category {} for a goal notification: {e}",
                goal.scope_value
            );
            fallback
        }
    }
}

/// Roadmap item 34: the duration wording for notification text — whole
/// minutes, hours abbreviated above 60 (`45 min`, `1 h`, `2 h 30 min`).
/// Pure and unit-tested; the UI has its own formatter.
fn format_duration_minutes(minutes: i64) -> String {
    let hours = minutes / 60;
    let mins = minutes % 60;
    if hours == 0 {
        format!("{mins} min")
    } else if mins == 0 {
        format!("{hours} h")
    } else {
        format!("{hours} h {mins} min")
    }
}

/// The notification text for a due goal (roadmap item 34) — pure, so the
/// wording is unit-tested without any OS or DB access. A `"min"` goal
/// announces the target met, a `"max"` goal the limit exceeded; the body
/// carries the scope, the tracked duration and the period word.
fn notification_text(goal: &Goal, current_ms: i64, scope_display: &str) -> (String, String) {
    let period_word = if goal.period == "week" {
        "this week"
    } else {
        "today"
    };
    let (title, bound) = if goal.kind == "min" {
        ("Goal reached", "target")
    } else {
        ("Limit exceeded", "limit")
    };
    let body = format!(
        "{scope_display}: {} {} ({bound}: {})",
        format_duration_minutes(current_ms / 60_000),
        period_word,
        format_duration_minutes(goal.target_minutes),
    );
    (title.to_string(), body)
}

/// Shows one due goal notification through the native OS channel
/// (roadmap item 34). The plugin's Rust-side path needs no capability
/// entry — permissions gate the JS IPC, not the backend. Failures are
/// logged and **never retried**: the claim was recorded before the show
/// attempt, so a duplicate toast on the next tick would be worse than
/// this single miss (at-most-once, DECISIONS.md).
fn send_goal_notification(app: &AppHandle, due: &DueNotification) {
    let (title, body) = notification_text(&due.goal, due.current_ms, &due.scope_display);
    match app
        .notification()
        .builder()
        .title(title.clone())
        .body(body.clone())
        .show()
    {
        Ok(()) => info!(
            "Sent goal notification for goal {} (period start {}): {title} — {body}",
            due.goal.id, due.period_start_ms,
        ),
        Err(e) => error!("Error showing goal notification: {e}"),
    }
}

// ---------------------------------------------------------------------
// Break reminders (roadmap item 35)
// ---------------------------------------------------------------------

/// Continuous tracked activity after which a break reminder fires. The
/// acceptance criterion asks for tested scheduling logic, not a
/// configurable threshold, and `Settings` has no break-related field —
/// so, like [`SESSION_GAP_TOLERANCE`], this is a constant (DECISIONS.md).
/// An hour is the classic uninterrupted-work nudge; with the 5 s tick
/// the reminder lands within one tick of crossing the threshold.
const BREAK_REMINDER_AFTER: TimeDelta = TimeDelta::minutes(60);

/// Roadmap item 35: the run key that should trigger a break reminder on
/// this tick, or `None` — the whole scheduling decision in one pure
/// function (no store, no clock, no OS), so the at-most-once guard is
/// unit-testable too. The caller records the returned key and stays
/// quiet on the same run.
///
/// The key is the session's `start_time` — unique per row (no ties, see
/// [`next_session_start`]) — so the caller reminds at most once per run
/// and, when the run breaks (new session, new key), can remind again.
///
/// Gates:
/// - an idle row never fires — idle time is the break itself (and an
///   idle sample splits sessions anyway, [`should_extend_session`]);
/// - a run below [`BREAK_REMINDER_AFTER`] never fires; a backwards
///   clock step (or a future `start_time`) gives negative elapsed,
///   below any positive threshold;
/// - the extend path preserves `start_time`, so elapsed measures the
///   whole run; the new-session path starts at `now`, so elapsed is ~0;
/// - a key equal to `reminded_for` (the run already reminded about)
///   suppresses the repeat — the at-most-once half of the decision.
fn break_reminder_due(
    entry: &ActivityEntry,
    now: DateTime<Utc>,
    reminded_for: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    if entry.is_idle {
        return None;
    }
    let run_start = entry.start_time;
    if now - run_start < BREAK_REMINDER_AFTER || reminded_for == Some(run_start) {
        return None;
    }
    Some(run_start)
}

/// The notification text for a break reminder (roadmap item 35) — pure,
/// so the wording is unit-tested without any OS access.
fn break_notification_text(minutes: i64) -> (String, String) {
    (
        "Time for a break".to_string(),
        format!(
            "You've been active for {} without a break — step away for a few minutes.",
            format_duration_minutes(minutes)
        ),
    )
}

/// Shows one break reminder through the native OS channel (roadmap
/// item 35), mirroring the goal path: failures are logged and never
/// retried. At-most-once per run comes from the in-memory key in
/// [`run_collector`]; after an app restart the key is gone, so a run
/// already past the threshold may remind once more (DECISIONS.md).
fn send_break_notification(app: &AppHandle, entry: &ActivityEntry) {
    let minutes = (Utc::now() - entry.start_time).num_minutes();
    let (title, body) = break_notification_text(minutes);
    match app
        .notification()
        .builder()
        .title(title.clone())
        .body(body.clone())
        .show()
    {
        Ok(()) => info!(
            "Sent break notification for the run starting {}: {title} — {body}",
            entry.start_time,
        ),
        Err(e) => error!("Error showing break notification: {e}"),
    }
}

// ---------------------------------------------------------------------
// Daily summary and quiet hours (roadmap item 37)
// ---------------------------------------------------------------------

/// Quiet hours: the local time-of-day window during which the collector
/// suppresses every proactive notification — goal reached, break
/// reminder, daily summary. The acceptance criterion asks for tested
/// window logic, not a configurable setting, and `Settings` has no
/// field for this — so, like [`BREAK_REMINDER_AFTER`], these are
/// constants (DECISIONS.md). 22:00 → 07:00 covers a typical night, and
/// the window wraps midnight, which [`is_quiet_at`] handles.
///
/// Suppression is deferral, not loss: while quiet, nothing is claimed
/// or consumed, so whatever was due fires on the first non-quiet tick.
/// A daily summary that matured at midnight therefore arrives as a
/// morning recap around 07:00 rather than a 00:00 toast.
const QUIET_HOURS_START: u32 = 22;
const QUIET_HOURS_END: u32 = 7;

/// The pure core of the quiet-hours check: is `minute_of_day`
/// (0..1440) inside the window from `start_hour` to `end_hour`? The
/// split from the [`DateTime<Local>`] adapter below lets tests sweep
/// every minute of the day without depending on the machine's zone.
///
/// - `start == end` is an empty window — never quiet.
/// - `start < end` is a same-day window: quiet on `[start, end)`.
/// - otherwise the window wraps midnight: quiet at or after `start`,
///   or before `end`.
fn is_quiet_at(minute_of_day: i64, start_hour: u32, end_hour: u32) -> bool {
    let start = i64::from(start_hour) * 60;
    let end = i64::from(end_hour) * 60;
    if start == end {
        return false;
    }
    if start < end {
        (start..end).contains(&minute_of_day)
    } else {
        minute_of_day >= start || minute_of_day < end
    }
}

/// [`is_quiet_at`] applied to a local time — the one-liner the
/// collector calls with its per-tick clock.
fn is_quiet(now: DateTime<Local>, start_hour: u32, end_hour: u32) -> bool {
    is_quiet_at(
        i64::from(now.hour()) * 60 + i64::from(now.minute()),
        start_hour,
        end_hour,
    )
}

/// What the collector should announce for yesterday (roadmap item 37):
/// the day's local-midnight anchor — the dedup key, opaque epoch-ms
/// exactly like a goal period anchor — the date label the toast shows,
/// and the recorded total.
struct DailySummaryDue {
    day_start_ms: i64,
    day_label: String,
    total_ms: i64,
}

/// The database operations the daily summary needs — the same
/// trait-for-testability pattern as [`GoalNotificationStore`], so the
/// due/defer/claim decision is unit-testable against a fake with no
/// database and no OS.
trait DailySummaryStore {
    /// Total ms recorded on the single day starting at `day_start_ms`
    /// (idle included — the dashboard "today total" definition), with
    /// `day_end_ms` the exclusive end of the window.
    fn daily_total_ms(
        &self,
        day_start_ms: i64,
        day_end_ms: i64,
    ) -> std::result::Result<i64, Box<dyn std::error::Error>>;
    /// Claims the day's summary; `true` when the claim is new (notify),
    /// `false` when it already existed (stay quiet).
    fn claim_daily_summary(&self, day_start_ms: i64) -> duckdb::Result<bool>;
}

impl DailySummaryStore for Database {
    fn daily_total_ms(
        &self,
        day_start_ms: i64,
        day_end_ms: i64,
    ) -> std::result::Result<i64, Box<dyn std::error::Error>> {
        Ok(self
            .get_daily_totals(&[day_start_ms], day_end_ms)?
            .first()
            .map(|day| day.total_ms)
            .unwrap_or(0))
    }
    fn claim_daily_summary(&self, day_start_ms: i64) -> duckdb::Result<bool> {
        Database::claim_daily_summary(self, day_start_ms)
    }
}

/// The date label the summary toast shows ("Jan 6") — pure, so the
/// wording is unit-tested. `%b` is the English month abbreviation
/// chrono always renders, zone-independent; `day()` is the day of month.
fn summary_day_label(date: NaiveDate) -> String {
    format!("{} {}", date.format("%b"), date.day())
}

/// The smallest recorded total a daily summary will announce. A day
/// below this — including a genuinely empty one — is skipped
/// **without claiming**: the toast could never read better than "0 min
/// recorded" (the body formats whole minutes), and leaving the claim
/// unspent means a day whose manual entries land later still announces
/// once the total crosses the threshold.
const MIN_SUMMARY_TOTAL_MS: i64 = 60_000;

/// Roadmap item 37: the daily summary for **yesterday**, due on this
/// tick? One decision — quiet gate, day computation, total read,
/// sub-minute skip, claim — with the clock and the store injected, so
/// every branch is unit-testable.
///
/// Semantics:
/// - While `quiet`, `None` without touching the store: nothing is
///   claimed or consumed, and the summary matures to fire on the first
///   non-quiet tick (deferral, not loss).
/// - A day whose total is below [`MIN_SUMMARY_TOTAL_MS`] is skipped
///   **without claiming** — a cheap recheck per tick — so a day whose
///   manual entries land after midnight still announces once they push
///   the total above the threshold, and the toast can never read "0 min
///   recorded".
/// - The claim is at-most-once and persistent (it survives restarts):
///   a new claim makes the summary due, an existing one stays quiet.
/// - Failures degrade to a log line, never a panic.
fn daily_summary_due(
    store: &impl DailySummaryStore,
    now: DateTime<Local>,
    quiet: bool,
) -> Option<DailySummaryDue> {
    if quiet {
        return None;
    }
    let yesterday = now.date_naive() - TimeDelta::days(1);
    let day_start_ms = local_midnight_ms(yesterday);
    let day_end_ms = local_midnight_ms(yesterday + TimeDelta::days(1));
    let total_ms = match store.daily_total_ms(day_start_ms, day_end_ms) {
        Ok(total) => total,
        Err(e) => {
            error!("Error reading the daily total for the summary: {e}");
            return None;
        }
    };
    if total_ms < MIN_SUMMARY_TOTAL_MS {
        return None;
    }
    match store.claim_daily_summary(day_start_ms) {
        Ok(true) => Some(DailySummaryDue {
            day_start_ms,
            day_label: summary_day_label(yesterday),
            total_ms,
        }),
        Ok(false) => {
            debug!("Daily summary for day start {day_start_ms} already claimed");
            None
        }
        Err(e) => {
            error!("Error claiming the daily summary: {e}");
            None
        }
    }
}

/// The notification text for a daily summary (roadmap item 37) — pure,
/// so the wording is unit-tested without any OS access.
fn daily_summary_text(summary: &DailySummaryDue) -> (String, String) {
    (
        "Daily summary".to_string(),
        format!(
            "{}: {} recorded.",
            summary.day_label,
            format_duration_minutes(summary.total_ms / 60_000)
        ),
    )
}

/// Shows one daily summary through the native OS channel (roadmap
/// item 37), mirroring the goal and break paths: failures are logged
/// and never retried. At-most-once per day comes from the persistent
/// claim taken **before** this call, so it survives restarts.
fn send_daily_summary(app: &AppHandle, summary: &DailySummaryDue) {
    let (title, body) = daily_summary_text(summary);
    match app
        .notification()
        .builder()
        .title(title.clone())
        .body(body.clone())
        .show()
    {
        Ok(()) => info!(
            "Sent daily summary for day start {}: {title} — {body}",
            summary.day_start_ms,
        ),
        Err(e) => error!("Error showing daily summary notification: {e}"),
    }
}

pub async fn run_collector(app: AppHandle) {
    let db = app.state::<DbState>();
    // Roadmap item 9: the same pause state the tray menu toggles.
    let pause = app.state::<PauseState>();
    let mut ticker = interval(Duration::from_secs(5));
    let mut was_paused = false;
    // Roadmap item 35: the run key (the session's `start_time`) already
    // reminded about, kept in memory for the life of this task — at most
    // one break notification per run, and a new session starts with a
    // fresh key. Deliberately not persisted: an app restart mid-run may
    // remind once more (DECISIONS.md).
    let mut break_reminded_for: Option<DateTime<Utc>> = None;

    // Roadmap item 13: enforce the retention period once at startup,
    // before the first tick. Settings and purge failures are logged and
    // swallowed — a retention problem must never stop the collector.
    {
        let store = db.lock().unwrap_or_else(|e| e.into_inner());
        match store.settings() {
            Ok(settings) => store.purge_if_retention_configured(&settings),
            Err(e) => error!("Error reading settings for retention purge: {e}"),
        }
    }

    loop {
        ticker.tick().await;

        // A manual pause or an active snooze stops recording entirely —
        // no sampling, no DB writes, no status emit. The pause is shared
        // with the tray; the gap it leaves behind is handled by the
        // existing (tested) session-gap logic, so paused time never
        // counts as activity. Transition edges are logged once each.
        let is_paused = pause.is_paused(Utc::now().timestamp_millis());
        if is_paused != was_paused {
            was_paused = is_paused;
            if is_paused {
                info!("Recording paused; collector ticks are skipped");
            } else {
                info!("Recording resumed");
            }
        }
        if is_paused {
            continue;
        }

        // Roadmap item 37: quiet hours — one local-clock read per tick,
        // shared by every proactive notification. While quiet, nothing
        // is claimed or consumed: due notifications defer to the first
        // non-quiet tick (a daily summary matured at midnight lands as
        // a morning recap).
        let now_local = Local::now();
        let quiet = is_quiet(now_local, QUIET_HOURS_START, QUIET_HOURS_END);

        // Roadmap item 34: goal notifications, checked on every unpaused
        // tick — independently of the tracking toggle (a manual entry can
        // push a goal over) and before sampling (a failed environment read
        // must not swallow a due notification). The collector is the only
        // component that runs regardless of window state, which is exactly
        // where a notification has to live: the webview may be hidden or
        // throttled. The lock is released before the OS show call; every
        // failure degrades to a log line (see `check_goal_notifications`).
        // Roadmap item 37: the goal check and the daily summary share one
        // lock scope, and quiet hours suppress both.
        if !quiet {
            let (due, daily_summary) = {
                let store = db.lock().unwrap_or_else(|e| e.into_inner());
                let due = check_goal_notifications(&*store, || now_local);
                let daily_summary = daily_summary_due(&*store, now_local, quiet);
                (due, daily_summary)
            };
            for notification in due {
                send_goal_notification(&app, &notification);
            }
            // The summary claim was already taken under the lock; the
            // OS show call happens outside it (roadmap item 37).
            if let Some(summary) = daily_summary {
                send_daily_summary(&app, &summary);
            }
        }

        // Read the configured idle threshold before sampling, so the
        // classifier uses the persisted value and never a literal (roadmap
        // item 7). A settings failure degrades like any other DB failure:
        // skip the tick, keep the loop alive.
        let idle_threshold_secs = {
            let store = db.lock().unwrap_or_else(|e| e.into_inner());
            match store.settings() {
                Ok(settings) => settings.idle_timeout_seconds,
                Err(e) => {
                    error!("Error reading settings: {}", e);
                    continue;
                }
            }
        };

        let Some(sample) = sample_environment(idle_threshold_secs) else {
            continue;
        };

        // The lock guard is scoped so it is released before the event emit.
        // A tick whose DB operations fail returns `None` (logged inside
        // `collect_tick`); the loop simply continues — a failing insert can
        // never kill the collector.
        let entry = {
            // Recover from a poisoned mutex: a panic while the lock was held
            // leaves the data usable (DuckDB statements are atomic), and
            // losing the collector task entirely would silently stop
            // tracking for the rest of the session.
            let store = db.lock().unwrap_or_else(|e| e.into_inner());
            collect_tick(&*store, &sample, Utc::now)
        };
        if let Some(entry) = entry {
            // Roadmap item 35: break reminder for the run just persisted.
            // Borrows the entry before it moves into `send_status`, and
            // runs outside the DB lock — the OS show call never blocks
            // the collector's store. A run is "continuous" by the house
            // session definition: same app, same idle/audio state, gaps
            // within tolerance (see `should_extend_session`).
            if let Some(run_start) = break_reminder_due(&entry, Utc::now(), break_reminded_for) {
                // Roadmap item 37: quiet hours defer the reminder —
                // the key is not recorded, so the same run surfaces
                // naturally on the first non-quiet tick (unless the
                // run has ended by then).
                if !quiet {
                    break_reminded_for = Some(run_start);
                    send_break_notification(&app, &entry);
                }
            }
            send_status(&app, entry);
        }
    }
}

fn get_active_window_infos() -> Option<ActiveWindow> {
    match get_active_window() {
        Ok(active_window) => {
            trace!("active window: {:#?}", active_window);
            Some(active_window)
        }
        Err(()) => {
            error!("error occurred while getting the active window");
            None
        }
    }
}

/// Pure idle classification (roadmap item 7): the user is idle once the
/// system has seen no input for at least the configured threshold — the
/// boundary is inclusive. Pure and unit-tested, with no system timer behind
/// it.
fn classify_idle(idle_secs: u64, threshold_secs: u64) -> bool {
    idle_secs >= threshold_secs
}

/// Pure activity classification (roadmap item 8): combines the time-based
/// idle signal with the audio and fullscreen signals, per the persisted
/// settings. A tick that is not idle by time is always active; a tick that
/// is idle by time is active only when the setting is on and audio is
/// playing or the window is fullscreen (videos, calls).
fn counts_as_active(
    is_idle_by_time: bool,
    is_audio_playing: bool,
    is_fullscreen: bool,
    media_counts_as_active: bool,
) -> bool {
    !is_idle_by_time || (media_counts_as_active && (is_audio_playing || is_fullscreen))
}

/// Whether a sample must never be recorded (roadmap item 10) — the pure
/// exclusion decision, unit-tested without any OS or DB access.
///
/// - An app is excluded when its `app_name`, its process file stem or its
///   process file name equals one of the `excluded_apps` entries
///   (case-insensitive). Comparing all three spellings means both
///   "Spotify" and "Spotify.exe" work no matter which form the OS or the
///   user provides.
/// - A window title is excluded when it *contains* one of the
///   `excluded_title_patterns` entries (case-insensitive substring, not a
///   glob or regex — the simplest useful rule; see DECISIONS.md).
/// - Blank patterns (empty or whitespace-only) are ignored: the empty
///   string is a substring of every title, so one accidental blank entry
///   must never silently stop all recording.
pub(crate) fn is_excluded(sample: &Sample, settings: &Settings) -> bool {
    let app_names = [
        sample.app_name.clone(),
        sample
            .process_path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
        sample
            .process_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string(),
    ];
    let excluded_app = settings.excluded_apps.iter().any(|excluded| {
        let excluded = excluded.trim().to_lowercase();
        !excluded.is_empty() && app_names.iter().any(|name| name.to_lowercase() == excluded)
    });
    if excluded_app {
        return true;
    }

    let title = sample.title.to_lowercase();
    settings.excluded_title_patterns.iter().any(|pattern| {
        let pattern = pattern.trim().to_lowercase();
        !pattern.is_empty() && title.contains(&pattern)
    })
}

fn is_user_idle(threshold_secs: u64) -> Option<bool> {
    match get_idle_time() {
        Ok(idle_time) => {
            let idle_secs = idle_time.as_secs();
            trace!(
                "Idle time: {} ms (idle threshold: {} s)",
                idle_time.as_millis(),
                threshold_secs
            );
            Some(classify_idle(idle_secs, threshold_secs))
        }
        Err(e) => {
            error!("Error getting idle time: {}", e);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        break_notification_text, break_reminder_due, check_goal_notifications, classify_idle,
        collect_tick, counts_as_active, daily_summary_due, daily_summary_text,
        format_duration_minutes, is_excluded, is_quiet, is_quiet_at, is_time_continuous,
        local_calendar_anchors, local_midnight_ms, next_session_end, next_session_start,
        notification_text, scope_display_name, should_extend_session, summary_day_label,
        ActivityStore, DailySummaryDue, DailySummaryStore, GoalNotificationStore, Sample,
        BREAK_REMINDER_AFTER, MIN_SUMMARY_TOTAL_MS, QUIET_HOURS_END, QUIET_HOURS_START,
        SESSION_GAP_TOLERANCE,
    };
    use crate::database::Database;
    use crate::shared::structs::{ActivityEntry, Goal, GoalProgress, Settings};
    use chrono::{
        DateTime, Datelike, Local, NaiveDate, TimeDelta, TimeZone, Timelike, Utc, Weekday,
    };
    use std::cell::{Cell, RefCell};
    use std::collections::{HashMap, HashSet};
    use std::path::PathBuf;

    fn sample(app: &str, is_idle: bool, is_audio_playing: bool) -> ActivityEntry {
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        ActivityEntry {
            start_time: t,
            end_time: t,
            title: format!("{app} title"),
            process_path: PathBuf::from(format!("C:\\{app}\\{app}.exe")),
            app_name: app.to_string(),
            is_idle,
            is_audio_playing,
        }
    }

    #[test]
    fn media_signals_rescue_idle_ticks_only_when_enabled() {
        // Not idle by time: active regardless of signals or setting.
        assert!(counts_as_active(false, false, false, false));
        assert!(counts_as_active(false, true, false, true));
        assert!(counts_as_active(false, false, true, false));
        assert!(counts_as_active(false, true, true, true));

        // Idle by time, setting off: never active — the pre-item-8
        // behaviour, unchanged for users who never opt in.
        assert!(!counts_as_active(true, false, false, false));
        assert!(!counts_as_active(true, true, false, false));
        assert!(!counts_as_active(true, false, true, false));
        assert!(!counts_as_active(true, true, true, false));

        // Idle by time, setting on: audio or fullscreen rescues the tick;
        // neither signal alone leaves it idle.
        assert!(!counts_as_active(true, false, false, true));
        assert!(counts_as_active(true, true, false, true));
        assert!(counts_as_active(true, false, true, true));
        assert!(counts_as_active(true, true, true, true));
    }

    #[test]
    fn the_combined_idle_flag_reaches_the_persisted_entry() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // Idle by time but playing audio, setting on: the persisted row
        // says active (`is_idle = false`).
        let mut audio_sample = sample_env("Video");
        audio_sample.is_idle = true;
        audio_sample.is_audio_playing = true;
        let on = FakeStore {
            settings: Settings {
                fullscreen_and_audio_count_as_active: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let entry = collect_tick(&on, &audio_sample, || now).unwrap();
        assert!(!entry.is_idle);

        // The same tick with the setting off (default store) stays idle.
        let entry = collect_tick(&FakeStore::default(), &audio_sample, || now).unwrap();
        assert!(entry.is_idle);

        // Fullscreen alone rescues the tick too, when the setting is on.
        let mut fullscreen_sample = sample_env("Video");
        fullscreen_sample.is_idle = true;
        fullscreen_sample.is_fullscreen = true;
        let entry = collect_tick(&on, &fullscreen_sample, || now).unwrap();
        assert!(!entry.is_idle);
    }

    #[test]
    fn idle_classification_uses_the_configured_threshold() {
        // Default threshold is 300 s (5 minutes) — the only default the
        // collector falls back to; the collector itself never carries a
        // literal (roadmap item 7).
        let default = Settings::default().idle_timeout_seconds;
        assert_eq!(default, 300);

        // Just below the default threshold: still active.
        assert!(!classify_idle(299, default));
        // Exactly at the threshold: idle (boundary is inclusive).
        assert!(classify_idle(300, default));
        assert!(classify_idle(301, default));
        assert!(classify_idle(3600, default));
        assert!(!classify_idle(0, default));
    }

    #[test]
    fn idle_classification_follows_a_custom_threshold() {
        // 1 minute
        assert!(!classify_idle(59, 60));
        assert!(classify_idle(60, 60));

        // 15 minutes
        assert!(!classify_idle(899, 900));
        assert!(classify_idle(900, 900));
        assert!(classify_idle(5400, 900));
    }

    #[test]
    fn same_app_and_state_extends_session() {
        assert!(should_extend_session(
            &sample("Code", false, false),
            "Code",
            false,
            false
        ));
        assert!(should_extend_session(
            &sample("Spotify", true, true),
            "Spotify",
            true,
            true
        ));
    }

    #[test]
    fn different_app_starts_new_session() {
        assert!(!should_extend_session(
            &sample("Code", false, false),
            "Firefox",
            false,
            false
        ));
    }

    #[test]
    fn idle_flip_starts_new_session() {
        assert!(!should_extend_session(
            &sample("Code", false, false),
            "Code",
            true,
            false
        ));
        assert!(!should_extend_session(
            &sample("Code", true, false),
            "Code",
            false,
            false
        ));
    }

    #[test]
    fn audio_flip_starts_new_session() {
        assert!(!should_extend_session(
            &sample("Spotify", false, true),
            "Spotify",
            false,
            false
        ));
        assert!(!should_extend_session(
            &sample("Spotify", false, false),
            "Spotify",
            false,
            true
        ));
    }

    #[test]
    fn gaps_within_tolerance_are_continuous() {
        let end = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        // Zero gap (same tick) and a normal 5 s tick.
        assert!(is_time_continuous(end, end, SESSION_GAP_TOLERANCE));
        assert!(is_time_continuous(
            end,
            end + TimeDelta::seconds(5),
            SESSION_GAP_TOLERANCE
        ));
        // Exactly at the tolerance still counts as continuous.
        assert!(is_time_continuous(
            end,
            end + SESSION_GAP_TOLERANCE,
            SESSION_GAP_TOLERANCE
        ));
        // A slightly late tick (e.g. 12 s) still continues the session.
        assert!(is_time_continuous(
            end,
            end + TimeDelta::seconds(12),
            SESSION_GAP_TOLERANCE
        ));
    }

    #[test]
    fn gaps_beyond_tolerance_are_discontinuous() {
        let end = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        // One nanosecond past the tolerance (locks in `<=` vs `<`).
        assert!(!is_time_continuous(
            end,
            end + SESSION_GAP_TOLERANCE + TimeDelta::nanoseconds(1),
            SESSION_GAP_TOLERANCE
        ));
        // One second past the tolerance.
        assert!(!is_time_continuous(
            end,
            end + SESSION_GAP_TOLERANCE + TimeDelta::seconds(1),
            SESSION_GAP_TOLERANCE
        ));
        // App closed for 10 minutes.
        assert!(!is_time_continuous(
            end,
            end + TimeDelta::minutes(10),
            SESSION_GAP_TOLERANCE
        ));
        // Overnight sleep / hibernate.
        assert!(!is_time_continuous(
            end,
            end + TimeDelta::hours(8),
            SESSION_GAP_TOLERANCE
        ));
    }

    #[test]
    fn backwards_clock_step_stays_continuous() {
        let end = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        // An NTP-style clock correction moves `now` before the recorded end.
        // That is still "the same session" as far as gap detection goes —
        // `next_session_end`/`next_session_start` keep every written time
        // from moving backwards instead.
        assert!(is_time_continuous(
            end,
            end - TimeDelta::minutes(1),
            SESSION_GAP_TOLERANCE
        ));
    }

    #[test]
    fn new_session_starts_at_now_when_time_moves_forward() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        // First sample ever.
        assert_eq!(next_session_start(now, None), now);
        // Normal continuation: the previous session ended 5 s ago.
        assert_eq!(
            next_session_start(now, Some(now - TimeDelta::seconds(5))),
            now
        );
        // Sleep / hibernate / shutdown gap: the start is `now`, and the old
        // row's end is left untouched by the collector, so the 8-hour gap
        // itself counts for no one.
        assert_eq!(
            next_session_start(now, Some(now - TimeDelta::hours(8))),
            now
        );
    }

    #[test]
    fn new_session_start_never_ties_or_overlaps_the_previous_end() {
        let previous_end = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        // Backwards clock step: `now` is an hour behind the recorded end.
        // The start is pushed past it — clamping to exactly `previous_end`
        // would let repeated inserts tie on `start_time`, and
        // `update_latest_entry` matches by `MAX(start_time)`.
        let now = previous_end - TimeDelta::hours(1);
        assert_eq!(
            next_session_start(now, Some(previous_end)),
            previous_end + TimeDelta::milliseconds(1)
        );
        // `now` exactly at the previous end also advances, so two rows can
        // never share a `start_time`.
        assert_eq!(
            next_session_start(previous_end, Some(previous_end)),
            previous_end + TimeDelta::milliseconds(1)
        );
        // Sub-millisecond-forward is still pushed to exactly +1 ms: the
        // result stays strictly ordered even at clock precision limits.
        assert_eq!(
            next_session_start(
                previous_end + TimeDelta::microseconds(500),
                Some(previous_end)
            ),
            previous_end + TimeDelta::milliseconds(1)
        );
    }

    #[test]
    fn extended_end_never_moves_backwards() {
        let current_end = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        // Normal extension moves the end forward.
        assert_eq!(
            next_session_end(current_end + TimeDelta::seconds(5), current_end),
            current_end + TimeDelta::seconds(5)
        );
        // Backwards clock step: the end stays put, never regressing below
        // the row's start.
        assert_eq!(
            next_session_end(current_end - TimeDelta::minutes(1), current_end),
            current_end
        );
    }

    fn sample_env(app: &str) -> Sample {
        Sample {
            app_name: app.to_string(),
            title: format!("{app} title"),
            process_path: PathBuf::from(format!("C:\\{app}\\{app}.exe")),
            is_idle: false,
            is_audio_playing: false,
            is_fullscreen: false,
        }
    }

    /// A store whose operations fail on demand, so tests can inject failures
    /// and prove a bad tick degrades to `None` instead of killing the loop.
    #[derive(Default)]
    struct FakeStore {
        latest: Option<ActivityEntry>,
        settings: Settings,
        fail_get: bool,
        fail_insert: bool,
        fail_update: bool,
        fail_settings: bool,
        /// Simulates the row-to-extend vanishing between read and update
        /// (only possible with a second DB writer): the update succeeds but
        /// matches zero rows.
        extend_matches_no_rows: bool,
        inserts: Cell<usize>,
        updates: Cell<usize>,
    }

    fn injected_failure() -> duckdb::Error {
        duckdb::Error::InvalidColumnName("injected failure".to_string())
    }

    impl ActivityStore for FakeStore {
        fn settings(&self) -> std::result::Result<Settings, Box<dyn std::error::Error>> {
            if self.fail_settings {
                return Err("injected settings failure".into());
            }
            Ok(self.settings.clone())
        }

        fn latest_entry(&self) -> duckdb::Result<Option<ActivityEntry>> {
            if self.fail_get {
                return Err(injected_failure());
            }
            Ok(self.latest.clone())
        }

        fn store_entry(&self, _entry: &ActivityEntry) -> duckdb::Result<()> {
            self.inserts.set(self.inserts.get() + 1);
            if self.fail_insert {
                return Err(injected_failure());
            }
            Ok(())
        }

        fn extend_latest_entry(&self, _entry: &ActivityEntry) -> duckdb::Result<usize> {
            self.updates.set(self.updates.get() + 1);
            if self.fail_update {
                return Err(injected_failure());
            }
            if self.extend_matches_no_rows {
                return Ok(0);
            }
            Ok(1)
        }
    }

    #[test]
    fn failing_insert_does_not_kill_the_loop() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // Five consecutive ticks against an always-failing insert: each one
        // degrades to `None` (logged inside `collect_tick`) instead of
        // panicking or aborting, so the loop keeps going.
        let mut failing = FakeStore {
            fail_insert: true,
            ..Default::default()
        };
        for _ in 0..5 {
            assert!(collect_tick(&failing, &sample_env("Code"), || now).is_none());
        }
        assert_eq!(
            failing.inserts.get(),
            5,
            "every tick must retry the insert; none may be skipped"
        );

        // Recovery on the *same* store: flipping the failure off means the
        // very next tick persists — nothing about the failing phase carries
        // over, so a transient DB error costs ticks, not the collector.
        failing.fail_insert = false;
        assert!(collect_tick(&failing, &sample_env("Code"), || now).is_some());
        assert_eq!(failing.inserts.get(), 6);
    }

    #[test]
    fn failing_read_and_update_degrade_to_none() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // A failing read skips the tick without touching the write path.
        let store = FakeStore {
            fail_get: true,
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || now).is_none());
        assert_eq!(store.inserts.get(), 0);
        assert_eq!(store.updates.get(), 0);

        // A successful read followed by a failing update: nothing is
        // reported as persisted, and a failed update must not fall back to
        // an insert (that would double-count the session).
        let later = now + TimeDelta::seconds(5);
        let store = FakeStore {
            fail_update: true,
            latest: Some(sample("Code", false, false)),
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || later).is_none());
        assert_eq!(store.updates.get(), 1);
        assert_eq!(
            store.inserts.get(),
            0,
            "a failed update must not be retried as an insert"
        );
    }

    #[test]
    fn extend_matching_no_rows_is_not_reported_as_persisted() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // The row-to-extend vanished between the read and the update (only
        // possible with a second DB writer). The update itself "succeeds"
        // but matches zero rows: nothing was persisted, so nothing may be
        // emitted — and it must not fall back to an insert either.
        let store = FakeStore {
            latest: Some(sample("Code", false, false)),
            extend_matches_no_rows: true,
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || now).is_none());
        assert_eq!(store.updates.get(), 1);
        assert_eq!(
            store.inserts.get(),
            0,
            "a zero-row update must not be retried as an insert"
        );
    }

    #[test]
    fn same_store_recovers_after_a_failed_update_and_extends_not_reinserts() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // One tick on a store whose update fails, then the same store with
        // the failure cleared: the loop keeps going (a failed tick returns
        // `None`, never propagates) and the next tick extends the session
        // in place instead of re-inserting — a transient DB error costs
        // ticks, not data integrity.
        let mut store = FakeStore {
            latest: Some(sample("Code", false, false)),
            fail_update: true,
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || now).is_none());
        assert_eq!(store.updates.get(), 1);

        store.fail_update = false;
        let later = now + TimeDelta::seconds(5);
        let entry = collect_tick(&store, &sample_env("Code"), || later).unwrap();
        assert_eq!(entry.end_time, later);
        assert_eq!(store.updates.get(), 2);
        assert_eq!(
            store.inserts.get(),
            0,
            "a recovered extend must not fall back to an insert"
        );
    }

    #[test]
    fn disabled_tracking_skips_the_tick_and_resumes_when_reenabled() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // A store that already has a session: with tracking off the tick
        // must neither extend it nor insert anything, and emit nothing.
        let mut store = FakeStore {
            settings: Settings {
                active_window_tracking: false,
                ..Default::default()
            },
            latest: Some(sample("Code", false, false)),
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || now).is_none());
        assert_eq!(store.inserts.get(), 0);
        assert_eq!(store.updates.get(), 0);

        // Re-enabling on the same store resumes recording on the next tick
        // (the toggle takes effect live, no restart needed): the 5 s gap is
        // within tolerance, so the existing session is extended.
        store.settings = Settings::default();
        let later = now + TimeDelta::seconds(5);
        let entry = collect_tick(&store, &sample_env("Code"), || later).unwrap();
        assert_eq!(entry.end_time, later);
        assert_eq!(store.updates.get(), 1);
        assert_eq!(store.inserts.get(), 0);
    }

    #[test]
    fn settings_read_failure_degrades_to_none() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // A failing settings read skips the tick before touching the write
        // path — same degradation as any other DB failure, logged inside
        // `collect_tick`, loop keeps going.
        let store = FakeStore {
            fail_settings: true,
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || now).is_none());
        assert_eq!(store.inserts.get(), 0);
        assert_eq!(
            store.updates.get(),
            0,
            "a settings failure must not reach the write path"
        );
    }

    #[test]
    fn excluded_apps_match_case_insensitively_in_any_spelling() {
        // Use a single filename so `Path` parses it the same way on Windows
        // and Unix: app name, stem, and file name all match as intended.
        let mut spotify = sample_env("Spotify");
        spotify.process_path = PathBuf::from("Spotify.exe");
        assert!(is_excluded(
            &spotify,
            &Settings {
                excluded_apps: vec!["SPOTIFY.EXE".to_string()],
                ..Default::default()
            }
        ));
        assert!(is_excluded(
            &spotify,
            &Settings {
                excluded_apps: vec!["spotify".to_string()],
                ..Default::default()
            }
        ));
        assert!(is_excluded(
            &sample_env("Code"),
            &Settings {
                excluded_apps: vec!["code".to_string()],
                ..Default::default()
            }
        ));

        // A different app is not excluded.
        assert!(!is_excluded(
            &sample_env("Code"),
            &Settings {
                excluded_apps: vec!["Firefox".to_string()],
                ..Default::default()
            }
        ));

        // Blank entries never exclude anything.
        assert!(!is_excluded(
            &sample_env("Code"),
            &Settings {
                excluded_apps: vec!["".to_string(), "   ".to_string()],
                ..Default::default()
            }
        ));
    }

    #[test]
    fn title_patterns_are_case_insensitive_substrings() {
        let mut secret = sample_env("Code");
        secret.title = "Q3 Confidential Roadmap - Editor".to_string();

        assert!(is_excluded(
            &secret,
            &Settings {
                excluded_title_patterns: vec!["confidential".to_string()],
                ..Default::default()
            }
        ));

        // A substring matches anywhere in the title, not just whole words.
        assert!(is_excluded(
            &secret,
            &Settings {
                excluded_title_patterns: vec!["road".to_string()],
                ..Default::default()
            }
        ));

        // A non-matching title is recorded.
        assert!(!is_excluded(
            &sample_env("Code"),
            &Settings {
                excluded_title_patterns: vec!["confidential".to_string()],
                ..Default::default()
            }
        ));
    }

    #[test]
    fn blank_title_patterns_never_exclude_anything() {
        // The empty string is a substring of every title: without the
        // blank guard, one accidental entry would silently stop all
        // recording.
        let settings = Settings {
            excluded_title_patterns: vec!["".to_string(), "   ".to_string()],
            ..Default::default()
        };
        assert!(!is_excluded(&sample_env("Code"), &settings));
        assert!(!is_excluded(&sample_env("Spotify"), &settings));
    }

    #[test]
    fn exclusions_skip_the_tick_without_touching_the_write_path() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // A store that already holds a session for the same app: an
        // excluded tick must neither insert nor extend, and emit nothing.
        let mut store = FakeStore {
            settings: Settings {
                excluded_apps: vec!["Code".to_string()],
                ..Default::default()
            },
            latest: Some(sample("Code", false, false)),
            ..Default::default()
        };
        assert!(collect_tick(&store, &sample_env("Code"), || now).is_none());
        assert_eq!(store.inserts.get(), 0);
        assert_eq!(store.updates.get(), 0);

        // Removing the exclusion on the same store resumes recording on
        // the next tick (the list is re-read every tick, so it takes
        // effect live): the 5 s gap is within tolerance, so the open
        // session is extended.
        store.settings = Settings::default();
        let later = now + TimeDelta::seconds(5);
        let entry = collect_tick(&store, &sample_env("Code"), || later).unwrap();
        assert_eq!(entry.end_time, later);
        // The open session was extended in place — not replaced by a fresh
        // insert (which would also produce `end_time == later`).
        assert_eq!(store.updates.get(), 1);
        assert_eq!(store.inserts.get(), 0);
    }

    /// Roadmap item 11: with recording window titles off, a new session
    /// row keeps its app name but no title; with it on (the default) the
    /// title is stored as before.
    #[test]
    fn record_window_titles_off_blanks_the_new_row_title() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // Off: the inserted row has an empty title but the app is recorded.
        let store = FakeStore {
            settings: Settings {
                record_window_titles: false,
                ..Default::default()
            },
            ..Default::default()
        };
        let entry = collect_tick(&store, &sample_env("Code"), || now).unwrap();
        assert_eq!(entry.title, "");
        assert_eq!(entry.app_name, "Code");
        assert_eq!(store.inserts.get(), 1);

        // On (default): the title is stored as before.
        let store = FakeStore::default();
        let entry = collect_tick(&store, &sample_env("Code"), || now).unwrap();
        assert_eq!(entry.title, "Code title");
    }

    /// The exclusion gate against a real (migrated) database: excluded
    /// apps and title patterns are never inserted — not even as an
    /// extension of an open session — while non-excluded samples record
    /// normally right afterwards.
    #[test]
    fn real_database_never_inserts_excluded_samples() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("exclusions.duckdb")).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        db.set_settings(&Settings {
            excluded_apps: vec!["Spotify".to_string()],
            excluded_title_patterns: vec!["confidential".to_string()],
            ..Default::default()
        })
        .unwrap();

        // Excluded app: nothing inserted, no latest row at all.
        assert!(collect_tick(&db, &sample_env("Spotify"), || t).is_none());
        assert!(db.get_latest_entry().unwrap().is_none());

        // Excluded title pattern: same — an app that would otherwise be
        // recorded is never persisted.
        let mut secret = sample_env("Code");
        secret.title = "Contract — confidential".to_string();
        assert!(collect_tick(&db, &secret, || t + TimeDelta::seconds(5)).is_none());
        assert!(db.get_latest_entry().unwrap().is_none());

        // A non-excluded sample records right afterwards.
        assert!(collect_tick(&db, &sample_env("Code"), || t + TimeDelta::seconds(10)).is_some());
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "Code");
    }

    /// Roadmap item 11 against a real (migrated) database: with the option
    /// off, the stored rows' title column is empty (even while the open
    /// session is extended), and turning it back on records titles again.
    #[test]
    fn real_database_leaves_the_title_column_empty_when_disabled() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("titles.duckdb")).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();
        db.set_settings(&Settings {
            record_window_titles: false,
            ..Default::default()
        })
        .unwrap();

        // Off: a row is inserted with the app name and an empty title.
        collect_tick(&db, &sample_env("Code"), || t).unwrap();
        let row = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(row.title, "");
        assert_eq!(row.app_name, "Code");

        // Off within the gap tolerance: the same row is extended, and the
        // title stays empty (extending never touches the stored title).
        collect_tick(&db, &sample_env("Code"), || t + TimeDelta::seconds(5)).unwrap();
        let row = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(row.title, "");
        // The start time pins the extend: a re-insert would also leave the
        // title empty, but would start a fresh row at t + 5 s.
        assert_eq!(row.start_time, t, "extending must not start a new row");
        assert_eq!(row.end_time, t + TimeDelta::seconds(5));

        // Back on: the next session records titles again (the list is
        // re-read every tick, so it takes effect live).
        db.set_settings(&Settings::default()).unwrap();
        collect_tick(&db, &sample_env("Firefox"), || t + TimeDelta::seconds(10)).unwrap();
        let row = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(row.app_name, "Firefox");
        assert_eq!(row.title, "Firefox title");
    }

    #[test]
    fn real_database_round_trips_through_the_tick() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("tick.duckdb")).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // First tick inserts a new session.
        let first = collect_tick(&db, &sample_env("Code"), || t).unwrap();
        assert_eq!(first.start_time, t);
        assert_eq!(
            db.get_latest_entry().unwrap().unwrap().app_name,
            "Code",
            "the trait impl must actually persist"
        );

        // Same state 5 s later extends that session in place.
        let later = t + TimeDelta::seconds(5);
        let second = collect_tick(&db, &sample_env("Code"), || later).unwrap();
        assert_eq!(second.end_time, later);
        let latest = db.get_latest_entry().unwrap().unwrap();
        assert_eq!(latest.end_time, later);
        assert_eq!(latest.start_time, t, "extending must not start a new row");

        // A different app starts a new row after the previous end.
        let third = collect_tick(&db, &sample_env("Firefox"), || {
            later + TimeDelta::seconds(5)
        })
        .unwrap();
        assert_eq!(third.start_time, later + TimeDelta::seconds(5));
        assert_eq!(db.get_latest_entry().unwrap().unwrap().app_name, "Firefox");
    }

    /// The settings gate against a real (migrated) database: defaults keep
    /// recording on, a persisted "off" stops the ticks, and turning it back
    /// on resumes — the whole persisted-settings path end to end.
    #[test]
    fn real_database_settings_gate_the_tick() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("gate.duckdb")).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // Fresh database: no settings row yet, defaults keep tracking on.
        assert!(collect_tick(&db, &sample_env("Code"), || t).is_some());

        // Persisted "tracking off": the next tick skips entirely.
        db.set_settings(&Settings {
            active_window_tracking: false,
            ..Default::default()
        })
        .unwrap();
        assert!(collect_tick(&db, &sample_env("Code"), || t + TimeDelta::seconds(5)).is_none());

        // Back on: recording resumes and extends the session from the first
        // tick (the 10 s gap is within tolerance).
        db.set_settings(&Settings::default()).unwrap();
        let later = t + TimeDelta::seconds(10);
        let entry = collect_tick(&db, &sample_env("Code"), || later).unwrap();
        assert_eq!(entry.end_time, later);
    }

    /// Roadmap item 20: the collector against a real database — manual
    /// rows are invisible to both of its operations. A manual row that
    /// starts in the future must not pin the next session's start (the
    /// insert branch), and a manual row newest by start must never be the
    /// one extended (the extend branch): recorded rows move, typed time
    /// never does.
    #[test]
    fn real_database_never_touches_manual_entries() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("manual.duckdb")).unwrap();
        let t = Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap();

        // The only row is a manual one far in the future.
        db.insert_manual_entry(
            t + TimeDelta::hours(5),
            t + TimeDelta::hours(6),
            "Planned work",
            "Code",
        )
        .unwrap();

        // Insert branch: the manual row must not push the recorded start
        // into the future — an unguarded `next_session_start` would anchor
        // on its end time.
        let first = collect_tick(&db, &sample_env("Code"), || t).unwrap();
        assert_eq!(first.start_time, t, "a manual row must not push the start");
        assert_eq!(first.end_time, t);

        let entries = db.all_entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[1].title, "Planned work");
        assert_eq!(entries[1].end_time, t + TimeDelta::hours(6));
        assert_eq!(
            db.get_latest_entry().unwrap().unwrap().start_time,
            t,
            "the read skips the manual row"
        );

        // Extend branch: a manual row newest by start must never be the
        // one extended. The tick lands 5 s after the recorded row's end —
        // within the 15 s gap tolerance — so the collector extends the
        // recorded row and leaves both manual rows untouched.
        db.insert_manual_entry(
            t + TimeDelta::minutes(20),
            t + TimeDelta::minutes(40),
            "Manual, newest by start",
            "Firefox",
        )
        .unwrap();
        let extended =
            collect_tick(&db, &sample_env("Code"), || t + TimeDelta::seconds(5)).unwrap();
        assert_eq!(extended.end_time, t + TimeDelta::seconds(5));

        let entries = db.all_entries().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(
            entries[0].end_time,
            t + TimeDelta::seconds(5),
            "the recorded row extends"
        );
        assert_eq!(entries[1].title, "Manual, newest by start");
        assert_eq!(
            entries[1].end_time,
            t + TimeDelta::minutes(40),
            "the newest-by-start manual row must not move"
        );
        assert_eq!(entries[2].title, "Planned work");
        assert_eq!(
            entries[2].end_time,
            t + TimeDelta::hours(6),
            "the far-future manual row must not move either"
        );
    }

    // -----------------------------------------------------------------
    // Roadmap item 34: goal notifications — local-calendar anchors,
    // due/dedup logic, wording, and the end-to-end path against a real
    // database.
    // -----------------------------------------------------------------

    /// A [`GoalNotificationStore`] with in-memory progress, a claim log
    /// with real dedup semantics, and failure injection on all three
    /// operations — the same pattern as `FakeStore` for `ActivityStore`.
    #[derive(Default)]
    struct FakeGoalStore {
        progress: Vec<GoalProgress>,
        categories: Vec<(i64, String)>,
        claimed: RefCell<HashSet<(i64, i64)>>,
        fail_progress: bool,
        fail_claim: bool,
        fail_category: bool,
    }

    impl GoalNotificationStore for FakeGoalStore {
        fn goal_progress(
            &self,
            _day_start_ms: i64,
            _week_start_ms: i64,
        ) -> std::result::Result<Vec<GoalProgress>, Box<dyn std::error::Error>> {
            if self.fail_progress {
                return Err("injected progress failure".into());
            }
            Ok(self.progress.clone())
        }

        fn claim_goal_notification(
            &self,
            goal_id: i64,
            period_start_ms: i64,
        ) -> duckdb::Result<bool> {
            if self.fail_claim {
                return Err(injected_failure());
            }
            Ok(self.claimed.borrow_mut().insert((goal_id, period_start_ms)))
        }

        fn category_name(&self, id: i64) -> duckdb::Result<Option<String>> {
            if self.fail_category {
                return Err(injected_failure());
            }
            Ok(self
                .categories
                .iter()
                .find(|(category_id, _)| *category_id == id)
                .map(|(_, name)| name.clone()))
        }
    }

    /// A goal fixture for the notification tests.
    fn goal(
        id: i64,
        kind: &str,
        scope_type: &str,
        scope_value: &str,
        period: &str,
        target_minutes: i64,
    ) -> Goal {
        Goal {
            id,
            kind: kind.to_string(),
            scope_type: scope_type.to_string(),
            scope_value: scope_value.to_string(),
            period: period.to_string(),
            target_minutes,
        }
    }

    fn progress_of(goal: Goal, current_ms: i64, reached: bool) -> GoalProgress {
        GoalProgress {
            goal,
            current_ms,
            reached,
        }
    }

    /// An instant interpreted as UTC then converted to local — every
    /// assertion below derives from `now` itself, so the tests hold on
    /// any machine's time zone.
    fn local_at(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Utc.with_ymd_and_hms(year, month, day, hour, minute, 0)
            .unwrap()
            .with_timezone(&Local)
    }

    /// The anchors track the instant's *local* day and Monday-first week
    /// in any time zone: the assertions are properties of `now`, never
    /// absolute values, so they hold on any machine.
    #[test]
    fn calendar_anchors_track_the_local_day_and_week() {
        for (hour, minute) in [(0u32, 30u32), (5, 0), (13, 45), (23, 59)] {
            let now = local_at(2026, 1, 7, hour, minute);
            let (day_start, week_start) = local_calendar_anchors(now);
            let now_ms = now.timestamp_millis();

            // The day anchor is at or before now, and today's — the
            // local-midnight fallback can push it an hour later, and a
            // DST-stretched day is 25 h, hence the 26 h bound.
            assert!(day_start <= now_ms, "the day anchor precedes now");
            assert!(
                now_ms - day_start < 26 * 3_600_000,
                "the day anchor is today's"
            );

            // The week anchor is at or before the day anchor and holds
            // the day: Monday through Sunday spans at most 7 days.
            assert!(
                week_start <= day_start,
                "the week starts no later than the day"
            );
            assert!(
                day_start - week_start < 7 * 86_400_000,
                "the week holds the day"
            );

            // Converting the anchors back lands on the right local
            // dates: the day anchor's date is `now`'s date at midnight
            // (one hour later at worst when the zone skipped midnight),
            // and the week anchor's date is that week's Monday.
            let day_dt = Local.timestamp_millis_opt(day_start).single().unwrap();
            assert_eq!(day_dt.date_naive(), now.date_naive());
            assert!(
                day_dt.time().hour() <= 1,
                "the day anchor is local midnight"
            );
            let week_dt = Local.timestamp_millis_opt(week_start).single().unwrap();
            let expected_monday = now.date_naive()
                - TimeDelta::days(i64::from(now.date_naive().weekday().num_days_from_monday()));
            assert_eq!(week_dt.date_naive(), expected_monday);
            assert_eq!(
                week_dt.weekday(),
                Weekday::Mon,
                "the week anchor is a Monday"
            );
        }
    }

    /// The week anchor is stable within a local week and rolls over to a
    /// strictly later Monday across it — the sweep covers 10 days of
    /// instants 90 minutes apart, so at least one Monday boundary is
    /// crossed in any time zone.
    #[test]
    fn the_week_anchor_rolls_over_on_monday() {
        let start = Utc.with_ymd_and_hms(2026, 1, 4, 12, 0, 0).unwrap();
        let mut prev_start: Option<i64> = None;
        let mut prev_monday: Option<NaiveDate> = None;
        let mut distinct: HashSet<i64> = HashSet::new();
        for step in 0..160 {
            let now = (start + TimeDelta::minutes((step as i64) * 90)).with_timezone(&Local);
            let (day_start, week_start) = local_calendar_anchors(now);
            let now_ms = now.timestamp_millis();
            assert!(day_start <= now_ms && now_ms - day_start < 26 * 3_600_000);
            assert!(week_start <= day_start && day_start - week_start < 7 * 86_400_000);

            let week_dt = Local.timestamp_millis_opt(week_start).single().unwrap();
            let expected_monday = now.date_naive()
                - TimeDelta::days(i64::from(now.date_naive().weekday().num_days_from_monday()));
            assert_eq!(week_dt.weekday(), Weekday::Mon);
            assert_eq!(week_dt.date_naive(), expected_monday);

            distinct.insert(week_start);
            if let Some(prev) = prev_start {
                if prev != week_start {
                    // A new anchor: the Monday only ever rolls forward.
                    assert!(
                        week_dt.date_naive() > prev_monday.unwrap(),
                        "the week only rolls forward, never back"
                    );
                }
            }
            prev_start = Some(week_start);
            prev_monday = Some(week_dt.date_naive());
        }
        // 10 days of instants span at least one Monday boundary in any
        // zone: more than one distinct anchor must have appeared.
        assert!(distinct.len() >= 2, "the sweep crossed a Monday boundary");
    }

    #[test]
    fn duration_wording_follows_whole_minutes() {
        assert_eq!(format_duration_minutes(0), "0 min");
        assert_eq!(format_duration_minutes(45), "45 min");
        assert_eq!(format_duration_minutes(59), "59 min");
        assert_eq!(format_duration_minutes(60), "1 h");
        assert_eq!(format_duration_minutes(120), "2 h");
        assert_eq!(format_duration_minutes(150), "2 h 30 min");
        assert_eq!(format_duration_minutes(1_440), "24 h");
    }

    #[test]
    fn notification_text_announces_targets_and_limits() {
        // A min goal met today: the target wording, the day word, the
        // scope and both durations.
        let g = goal(1, "min", "app", "Code", "day", 120);
        let (title, body) = notification_text(&g, 150 * 60_000, "Code");
        assert_eq!(title, "Goal reached");
        assert_eq!(body, "Code: 2 h 30 min today (target: 2 h)");

        // A max goal hit this week: the limit wording, the week word.
        let g = goal(2, "max", "app", "Browser", "week", 60);
        let (title, body) = notification_text(&g, 60 * 60_000, "Browser");
        assert_eq!(title, "Limit exceeded");
        assert_eq!(body, "Browser: 1 h this week (limit: 1 h)");

        // Sub-hour targets keep whole minutes on both sides.
        let g = goal(3, "min", "app", "Reading", "day", 45);
        let (title, body) = notification_text(&g, 45 * 60_000, "Reading");
        assert_eq!(title, "Goal reached");
        assert_eq!(body, "Reading: 45 min today (target: 45 min)");
    }

    #[test]
    fn check_returns_reached_goals_with_their_period_anchor() {
        let store = FakeGoalStore {
            progress: vec![
                // Reached: a day goal (due) and a week goal (due); two
                // not-reached goals stay quiet.
                progress_of(goal(1, "min", "app", "Code", "day", 60), 90 * 60_000, true),
                progress_of(
                    goal(2, "max", "app", "Browser", "week", 60),
                    75 * 60_000,
                    true,
                ),
                progress_of(
                    goal(3, "min", "app", "Notes", "day", 120),
                    30 * 60_000,
                    false,
                ),
                progress_of(
                    goal(4, "min", "category", "1", "week", 60),
                    61 * 60_000,
                    false,
                ),
            ],
            categories: vec![(1, "Work".to_string())],
            ..Default::default()
        };
        let now = local_at(2026, 1, 7, 12, 0);
        let (day_start, week_start) = local_calendar_anchors(now);

        let due = check_goal_notifications(&store, || now);
        assert_eq!(due.len(), 2, "only the reached goals are due");
        assert_eq!(due[0].goal.id, 1);
        assert_eq!(due[0].current_ms, 90 * 60_000);
        assert_eq!(due[0].scope_display, "Code");
        assert_eq!(
            due[0].period_start_ms, day_start,
            "a day goal keys on today"
        );
        assert_eq!(due[1].goal.id, 2);
        assert_eq!(
            due[1].period_start_ms, week_start,
            "a week goal keys on Monday"
        );
    }

    #[test]
    fn check_dedups_each_period_once() {
        let store = FakeGoalStore {
            progress: vec![progress_of(
                goal(1, "min", "app", "Code", "day", 60),
                90 * 60_000,
                true,
            )],
            ..Default::default()
        };
        let now = local_at(2026, 1, 7, 12, 0);

        // First tick: due. Every later tick within the same period: quiet
        // — the claim is recorded before the toast, at-most-once.
        assert_eq!(check_goal_notifications(&store, || now).len(), 1);
        for _ in 0..5 {
            assert!(check_goal_notifications(&store, || now).is_empty());
        }

        // The next period claims again — the anchor is part of the key.
        let next_day = now + TimeDelta::days(1);
        assert_eq!(check_goal_notifications(&store, || next_day).len(), 1);
    }

    #[test]
    fn check_degrades_on_store_failures() {
        let now = local_at(2026, 1, 7, 12, 0);
        let reached = progress_of(goal(1, "min", "app", "Code", "day", 60), 90 * 60_000, true);

        // A failing progress read yields no notifications — and no panic:
        // a broken check must never cost a tracking tick.
        let store = FakeGoalStore {
            progress: vec![reached.clone()],
            fail_progress: true,
            ..Default::default()
        };
        assert!(check_goal_notifications(&store, || now).is_empty());

        // A failing claim records nothing, so the tick stays quiet — but
        // the next tick (with the failure gone) still claims normally:
        // only a *successful* claim suppresses a later notification.
        let mut store = FakeGoalStore {
            progress: vec![reached],
            fail_claim: true,
            ..Default::default()
        };
        assert!(check_goal_notifications(&store, || now).is_empty());
        assert!(
            store.claimed.borrow().is_empty(),
            "a failed claim records nothing"
        );
        store.fail_claim = false;
        assert_eq!(
            check_goal_notifications(&store, || now).len(),
            1,
            "the next tick claims normally"
        );
    }

    #[test]
    fn scope_display_resolves_categories_with_fallbacks() {
        let store = FakeGoalStore {
            categories: vec![(1, "Work".to_string())],
            ..Default::default()
        };

        // App scope: the app name as-is.
        let g = goal(1, "min", "app", "Code", "day", 60);
        assert_eq!(scope_display_name(&store, &g), "Code");

        // Category scope: the resolved name.
        let g = goal(2, "min", "category", "1", "day", 60);
        assert_eq!(scope_display_name(&store, &g), "Work");

        // A deleted category: the generic label, not a failure.
        let g = goal(3, "min", "category", "99", "day", 60);
        assert_eq!(scope_display_name(&store, &g), "category 99");

        // A hand-edited non-numeric category scope: same fallback.
        let g = goal(4, "min", "category", "not-an-id", "day", 60);
        assert_eq!(scope_display_name(&store, &g), "category not-an-id");

        // A failing lookup degrades to the fallback too.
        let broken = FakeGoalStore {
            categories: vec![(1, "Work".to_string())],
            fail_category: true,
            ..Default::default()
        };
        let g = goal(5, "min", "category", "1", "day", 60);
        assert_eq!(scope_display_name(&broken, &g), "category 1");
    }

    /// Roadmap item 34: the whole trigger path against a real database —
    /// stored entries push goals over, the check fires once per period,
    /// and week goals key on the Monday anchor. (Delivery to the OS is
    /// manual — see MANUAL_CHECKS.md.)
    #[test]
    fn real_database_triggers_and_dedups_goal_notifications() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("notify.duckdb")).unwrap();
        let now = Local::now();

        // Two hours of active "Code" inside today's local day. The entry
        // starts at local midnight and may end after "now" — harmless:
        // the goal window is the period, not the clock, so the session
        // counts in full at any hour and the test is deterministic.
        let midnight = Local
            .timestamp_millis_opt(local_midnight_ms(now.date_naive()))
            .single()
            .unwrap();
        db.insert_activity_entry(&ActivityEntry {
            start_time: midnight.with_timezone(&Utc),
            end_time: midnight.with_timezone(&Utc) + TimeDelta::hours(2),
            title: "Code title".to_string(),
            process_path: PathBuf::from("C:\\Code\\Code.exe"),
            app_name: "Code".to_string(),
            is_idle: false,
            is_audio_playing: false,
        })
        .unwrap();

        // A 60-minute day goal on "Code": reached by the 2 h session. A
        // max goal on "Browser" with no tracked time: not reached, quiet.
        let day_goal = db.create_goal("min", "app", "Code", "day", 60).unwrap();
        let _limit_goal = db.create_goal("max", "app", "Browser", "day", 60).unwrap();

        let (day_start, week_start) = local_calendar_anchors(now);
        let due = check_goal_notifications(&db, || now);
        assert_eq!(due.len(), 1, "only the reached goal is due");
        assert_eq!(due[0].goal.id, day_goal.id);
        assert_eq!(due[0].current_ms, 2 * 3_600_000);
        assert_eq!(due[0].scope_display, "Code");
        assert_eq!(due[0].period_start_ms, day_start);

        // Every later tick within the period: deduped.
        assert!(check_goal_notifications(&db, || now).is_empty());

        // A week goal on "Code" keys on the Monday anchor and fires once.
        let week_goal = db.create_goal("min", "app", "Code", "week", 60).unwrap();
        let due = check_goal_notifications(&db, || now);
        assert_eq!(due.len(), 1, "the new week goal is due");
        assert_eq!(due[0].goal.id, week_goal.id);
        assert_eq!(due[0].period_start_ms, week_start);
        assert!(check_goal_notifications(&db, || now).is_empty());
    }

    // -----------------------------------------------------------------
    // Roadmap item 35: break reminders — threshold logic, run keys,
    // wording, and the tick wiring. (Delivery to the OS is manual — see
    // MANUAL_CHECKS.md.)
    // -----------------------------------------------------------------

    /// An active entry for a run that started `started_ago` before `now`
    /// and is still ongoing — its `end_time` sits one second before
    /// `now`, inside `SESSION_GAP_TOLERANCE`, so a tick extends it
    /// instead of starting a new row.
    fn ongoing_run(started_ago: TimeDelta, now: DateTime<Utc>, app: &str) -> ActivityEntry {
        ActivityEntry {
            start_time: now - started_ago,
            end_time: now - TimeDelta::seconds(1),
            title: format!("{app} title"),
            process_path: PathBuf::from(format!("C:\\{app}\\{app}.exe")),
            app_name: app.to_string(),
            is_idle: false,
            is_audio_playing: false,
        }
    }

    #[test]
    fn break_reminder_fires_only_at_or_above_the_threshold() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();

        // One second below the threshold: quiet.
        assert!(break_reminder_due(
            &ongoing_run(BREAK_REMINDER_AFTER - TimeDelta::seconds(1), now, "Code"),
            now,
            None
        )
        .is_none());

        // Exactly at the threshold: due, keyed on the run's start.
        assert_eq!(
            break_reminder_due(&ongoing_run(BREAK_REMINDER_AFTER, now, "Code"), now, None),
            Some(now - BREAK_REMINDER_AFTER)
        );

        // Well past: still due — the at-most-once key dedups the repeats.
        assert_eq!(
            break_reminder_due(&ongoing_run(TimeDelta::hours(3), now, "Code"), now, None),
            Some(now - TimeDelta::hours(3))
        );
    }

    #[test]
    fn break_reminder_ignores_idle_runs_and_backwards_clocks() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();

        // An idle run never fires: idle time is the break itself, and an
        // idle sample splits sessions anyway (should_extend_session).
        let mut idle = ongoing_run(TimeDelta::hours(3), now, "Code");
        idle.is_idle = true;
        assert!(break_reminder_due(&idle, now, None).is_none());

        // A start in the future (backwards clock step, NTP correction):
        // negative elapsed is below any positive threshold.
        let mut future = ongoing_run(TimeDelta::hours(3), now, "Code");
        future.start_time = now + TimeDelta::minutes(5);
        assert!(break_reminder_due(&future, now, None).is_none());
    }

    #[test]
    fn the_at_most_once_key_suppresses_repeats_and_resets_with_new_runs() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();
        let run = ongoing_run(TimeDelta::hours(2), now, "Code");

        // The first tick past the threshold fires, keyed on the run.
        let key = break_reminder_due(&run, now, None);
        assert_eq!(key, Some(now - TimeDelta::hours(2)));

        // Every later tick of the same run — the caller has recorded the
        // key — stays quiet. Without the guard these would all re-fire.
        assert_eq!(break_reminder_due(&run, now, key), None);
        assert_eq!(
            break_reminder_due(&run, now + TimeDelta::seconds(5), key),
            None
        );

        // The run broke: a new session row keys differently, so the
        // reminder may fire again.
        let later = now + TimeDelta::hours(3);
        let next_run = ongoing_run(TimeDelta::hours(2), later, "Code");
        let next_key = break_reminder_due(&next_run, later, key);
        assert_eq!(next_key, Some(later - TimeDelta::hours(2)));
        assert_ne!(next_key, key, "a new run must not inherit the old key");
    }

    #[test]
    fn break_wording_carries_the_continuous_duration() {
        let (title, body) = break_notification_text(90);
        assert_eq!(title, "Time for a break");
        assert!(
            body.contains("for 1 h 30 min without"),
            "the body must carry the formatted run duration: {body}"
        );

        // The exact-hour abbreviation is pinned tightly enough that
        // "11 h" or "1 h 30 min" cannot satisfy it.
        let (_, body) = break_notification_text(60);
        assert!(
            body.contains("for 1 h without"),
            "exact hours abbreviate: {body}"
        );
    }

    /// A store whose `latest` actually evolves like the database's —
    /// inserts and extends replace it — so a multi-tick test reads as a
    /// sequence instead of re-reading a static fixture. Settings are the
    /// defaults (tracking on, nothing excluded).
    #[derive(Default)]
    struct EvolvingStore {
        latest: RefCell<Option<ActivityEntry>>,
    }

    impl ActivityStore for EvolvingStore {
        fn settings(&self) -> std::result::Result<Settings, Box<dyn std::error::Error>> {
            Ok(Settings::default())
        }

        fn latest_entry(&self) -> duckdb::Result<Option<ActivityEntry>> {
            Ok(self.latest.borrow().clone())
        }

        fn store_entry(&self, entry: &ActivityEntry) -> duckdb::Result<()> {
            *self.latest.borrow_mut() = Some(entry.clone());
            Ok(())
        }

        fn extend_latest_entry(&self, entry: &ActivityEntry) -> duckdb::Result<usize> {
            *self.latest.borrow_mut() = Some(entry.clone());
            Ok(1)
        }
    }

    /// Roadmap item 35: the tick wiring — `collect_tick`'s persisted
    /// entry feeds `break_reminder_due`, so an unbroken long run surfaces
    /// a reminder key once, while any state change (new app, idle) starts
    /// a fresh run that is not due. The store evolves across ticks like
    /// the real database.
    #[test]
    fn collect_tick_feeds_the_break_reminder_key() {
        let now = Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap();
        let store = EvolvingStore {
            latest: RefCell::new(Some(ongoing_run(TimeDelta::hours(2), now, "Code"))),
        };

        // Tick 1 extends the two-hour-old run; the extend path preserves
        // `start_time`, so the result is due, keyed on the run's start.
        let entry = collect_tick(&store, &sample_env("Code"), || now).unwrap();
        assert_eq!(entry.start_time, now - TimeDelta::hours(2));
        let key = break_reminder_due(&entry, now, None);
        assert_eq!(key, Some(now - TimeDelta::hours(2)));

        // Tick 2, five seconds later, same run: the recorded key
        // suppresses the repeat — at most one toast per run.
        let later = now + TimeDelta::seconds(5);
        let entry = collect_tick(&store, &sample_env("Code"), || later).unwrap();
        assert_eq!(entry.start_time, now - TimeDelta::hours(2));
        assert_eq!(break_reminder_due(&entry, later, key), None);

        // Tick 3 switches apps: the fresh row starts at `now`, so the
        // new run is not due (elapsed ~0).
        let switch = later + TimeDelta::seconds(5);
        let entry = collect_tick(&store, &sample_env("Word"), || switch).unwrap();
        assert_eq!(entry.start_time, switch);
        assert_eq!(break_reminder_due(&entry, switch, key), None);

        // Tick 4 goes idle: the break has begun — an idle row never fires.
        let idle_at = switch + TimeDelta::seconds(5);
        let mut idle_sample = sample_env("Code");
        idle_sample.is_idle = true;
        let entry = collect_tick(&store, &idle_sample, || idle_at).unwrap();
        assert!(entry.is_idle);
        assert_eq!(entry.start_time, idle_at);
        assert_eq!(break_reminder_due(&entry, idle_at, key), None);
    }

    // -----------------------------------------------------------------
    // Roadmap item 37: daily summary and quiet hours — window logic,
    // deferral semantics, wording, and the real database. (Delivery to
    // the OS is manual — see MANUAL_CHECKS.md.)
    // -----------------------------------------------------------------

    /// A wall-clock local time on a fixed date — for the quiet-hours
    /// adapter tests, which are about local time-of-day, not instants.
    /// Safe on any zone: no current zone observes a DST transition on
    /// 2026-01-07 (northern DST ended in Oct/Nov 2025; the
    /// southern-hemisphere one runs Oct–Apr, a constant offset in
    /// January), so `.single()` cannot miss.
    fn local_wall(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        NaiveDate::from_ymd_opt(year, month, day)
            .unwrap()
            .and_hms_opt(hour, minute, 0)
            .unwrap()
            .and_local_timezone(Local)
            .single()
            .unwrap()
    }

    #[test]
    fn quiet_window_wraps_overnight_and_pins_both_boundaries() {
        // The shipped window: 22:00 → 07:00 local.
        assert!(!is_quiet(
            local_wall(2026, 1, 7, 21, 59),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(is_quiet(
            local_wall(2026, 1, 7, 22, 0),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(is_quiet(
            local_wall(2026, 1, 7, 23, 59),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(is_quiet(
            local_wall(2026, 1, 8, 0, 0),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(is_quiet(
            local_wall(2026, 1, 8, 3, 45),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(is_quiet(
            local_wall(2026, 1, 8, 6, 59),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(!is_quiet(
            local_wall(2026, 1, 8, 7, 0),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
        assert!(!is_quiet(
            local_wall(2026, 1, 8, 12, 30),
            QUIET_HOURS_START,
            QUIET_HOURS_END
        ));
    }

    #[test]
    fn quiet_window_logic_sweeps_every_minute_of_day() {
        // Exhaustive sweep of the pure core: every minute of the day
        // against the shipped overnight window. Quiet is everything
        // outside 07:00–21:59 (minute 420 to 1320): 540 quiet minutes.
        for minute in 0..1440 {
            let expected = !(420..1320).contains(&minute);
            assert_eq!(
                is_quiet_at(minute, QUIET_HOURS_START, QUIET_HOURS_END),
                expected,
                "minute {minute} of the day"
            );
        }
        let quiet_minutes: usize = (0..1440)
            .filter(|m| is_quiet_at(*m, QUIET_HOURS_START, QUIET_HOURS_END))
            .count();
        assert_eq!(quiet_minutes, 540, "nine quiet hours a day");

        // A same-day window (09:00 → 17:00) is the half-open range.
        for minute in 0..1440 {
            assert_eq!(
                is_quiet_at(minute, 9, 17),
                (540..1020).contains(&minute),
                "minute {minute} of the day"
            );
        }

        // An empty window (start == end) is never quiet — the
        // degenerate case must not swallow the whole day.
        for minute in 0..1440 {
            assert!(!is_quiet_at(minute, 12, 12), "minute {minute} of the day");
        }
    }

    #[test]
    fn summary_label_uses_the_short_month_and_day() {
        assert_eq!(
            summary_day_label(NaiveDate::from_ymd_opt(2026, 1, 6).unwrap()),
            "Jan 6"
        );
        assert_eq!(
            summary_day_label(NaiveDate::from_ymd_opt(2026, 3, 24).unwrap()),
            "Mar 24"
        );
        assert_eq!(
            summary_day_label(NaiveDate::from_ymd_opt(2026, 11, 19).unwrap()),
            "Nov 19"
        );
    }

    /// A fake summary store: totals per day anchor, claims as a set,
    /// failures on demand — the [`GoalNotificationStore`] pattern.
    #[derive(Default)]
    struct FakeDailySummaryStore {
        totals: RefCell<HashMap<i64, i64>>,
        claimed: RefCell<HashSet<i64>>,
        fail_total: bool,
        fail_claim: bool,
    }

    impl DailySummaryStore for FakeDailySummaryStore {
        fn daily_total_ms(
            &self,
            day_start_ms: i64,
            _day_end_ms: i64,
        ) -> std::result::Result<i64, Box<dyn std::error::Error>> {
            if self.fail_total {
                return Err("injected total failure".into());
            }
            Ok(*self.totals.borrow().get(&day_start_ms).unwrap_or(&0))
        }

        fn claim_daily_summary(&self, day_start_ms: i64) -> duckdb::Result<bool> {
            if self.fail_claim {
                return Err(injected_failure());
            }
            Ok(self.claimed.borrow_mut().insert(day_start_ms))
        }
    }

    #[test]
    fn daily_summary_fires_once_per_completed_day() {
        let now = local_at(2026, 1, 7, 12, 0);
        let store = FakeDailySummaryStore::default();

        // Yesterday's anchor — derived from `now` through the same
        // calendar math the function uses, so the test holds in any
        // zone (a hardcoded date would break at UTC+13/14, where the
        // local day of a UTC instant differs).
        let yesterday = now.date_naive() - TimeDelta::days(1);
        let day_start = local_midnight_ms(yesterday);
        store.totals.borrow_mut().insert(day_start, 90 * 60_000);

        let due = daily_summary_due(&store, now, false).unwrap();
        assert_eq!(due.day_start_ms, day_start);
        assert_eq!(due.day_label, summary_day_label(yesterday));
        assert_eq!(due.total_ms, 90 * 60_000);

        // Every later tick: claimed, so quiet.
        assert!(daily_summary_due(&store, now, false).is_none());
        assert!(daily_summary_due(&store, now + TimeDelta::hours(6), false).is_none());

        // The next day is an independent key.
        let tomorrow = local_at(2026, 1, 8, 9, 0);
        let next_yesterday = tomorrow.date_naive() - TimeDelta::days(1);
        let next_start = local_midnight_ms(next_yesterday);
        store.totals.borrow_mut().insert(next_start, 45 * 60_000);
        let due = daily_summary_due(&store, tomorrow, false).unwrap();
        assert_eq!(due.day_start_ms, next_start);
        assert_eq!(due.day_label, summary_day_label(next_yesterday));
    }

    #[test]
    fn daily_summary_skips_empty_days_without_claiming() {
        let now = local_at(2026, 1, 7, 12, 0);
        let store = FakeDailySummaryStore::default();

        // No time recorded yesterday: nothing due, and — crucially —
        // nothing claimed, so a later manual entry can still announce.
        assert!(daily_summary_due(&store, now, false).is_none());
        assert!(store.claimed.borrow().is_empty());

        let yesterday = now.date_naive() - TimeDelta::days(1);
        let day_start = local_midnight_ms(yesterday);

        // 45 seconds: below the whole minute the toast can express —
        // still skipped without claiming, so a later correction
        // announces instead of a "0 min recorded" toast.
        store.totals.borrow_mut().insert(day_start, 45_000);
        assert!(daily_summary_due(&store, now, false).is_none());
        assert!(store.claimed.borrow().is_empty());

        // A full minute — the threshold itself — lands: now due, once.
        store
            .totals
            .borrow_mut()
            .insert(day_start, MIN_SUMMARY_TOTAL_MS);
        assert!(daily_summary_due(&store, now, false).is_some());
        assert!(daily_summary_due(&store, now, false).is_none());
    }

    #[test]
    fn quiet_hours_defer_the_summary_without_consuming_it() {
        let now = local_at(2026, 1, 7, 12, 0);
        let store = FakeDailySummaryStore::default();
        let yesterday = now.date_naive() - TimeDelta::days(1);
        store
            .totals
            .borrow_mut()
            .insert(local_midnight_ms(yesterday), 2 * 3_600_000);

        // Quiet: deferred — nothing claimed, nothing consumed.
        assert!(daily_summary_due(&store, now, true).is_none());
        assert!(store.claimed.borrow().is_empty());

        // The first non-quiet tick: the very same summary fires.
        let due = daily_summary_due(&store, now, false).unwrap();
        assert_eq!(due.total_ms, 2 * 3_600_000);
        assert_eq!(due.day_label, summary_day_label(yesterday));
    }

    #[test]
    fn daily_summary_degrades_on_store_failures() {
        let now = local_at(2026, 1, 7, 12, 0);

        // A failing total read: nothing due, nothing claimed.
        let store = FakeDailySummaryStore {
            fail_total: true,
            ..Default::default()
        };
        assert!(daily_summary_due(&store, now, false).is_none());
        assert!(store.claimed.borrow().is_empty());

        // A failing claim also degrades — and claims nothing.
        let store = FakeDailySummaryStore {
            fail_claim: true,
            ..Default::default()
        };
        let yesterday = now.date_naive() - TimeDelta::days(1);
        store
            .totals
            .borrow_mut()
            .insert(local_midnight_ms(yesterday), 60 * 60_000);
        assert!(daily_summary_due(&store, now, false).is_none());

        // Cleared: the summary fires on a healthy store.
        let store = FakeDailySummaryStore::default();
        store
            .totals
            .borrow_mut()
            .insert(local_midnight_ms(yesterday), 60 * 60_000);
        assert!(daily_summary_due(&store, now, false).is_some());
    }

    #[test]
    fn daily_summary_wording() {
        let summary = DailySummaryDue {
            day_start_ms: 0,
            day_label: "Jan 6".to_string(),
            total_ms: 90 * 60_000,
        };
        let (title, body) = daily_summary_text(&summary);
        assert_eq!(title, "Daily summary");
        assert_eq!(body, "Jan 6: 1 h 30 min recorded.");

        let summary = DailySummaryDue {
            day_start_ms: 0,
            day_label: "Mar 24".to_string(),
            total_ms: 45 * 60_000,
        };
        let (_, body) = daily_summary_text(&summary);
        assert_eq!(body, "Mar 24: 45 min recorded.");
    }

    /// Roadmap item 37 end-to-end against a real database: yesterday's
    /// tracked time is the summary's total — today's is excluded by the
    /// window — and the claim dedups every later tick. (Delivery to the
    /// OS is manual — see MANUAL_CHECKS.md.)
    #[test]
    fn real_database_triggers_the_daily_summary() {
        let dir = tempfile::TempDir::new().unwrap();
        let db = Database::open(&dir.path().join("summary.duckdb")).unwrap();
        let now = Local::now();

        // Two hours of active "Code" yesterday, one hour today. The
        // entries start at local midnight and may end after "now" —
        // harmless: the summary window is the day, not the clock, so
        // the sessions count in full at any hour.
        let midnight_today = Local
            .timestamp_millis_opt(local_midnight_ms(now.date_naive()))
            .single()
            .unwrap();
        let yesterday = now.date_naive() - TimeDelta::days(1);
        let midnight_yesterday = Local
            .timestamp_millis_opt(local_midnight_ms(yesterday))
            .single()
            .unwrap();
        db.insert_activity_entry(&ActivityEntry {
            start_time: midnight_yesterday.with_timezone(&Utc),
            end_time: midnight_yesterday.with_timezone(&Utc) + TimeDelta::hours(2),
            title: "Code title".to_string(),
            process_path: PathBuf::from("C:\\Code\\Code.exe"),
            app_name: "Code".to_string(),
            is_idle: false,
            is_audio_playing: false,
        })
        .unwrap();
        db.insert_activity_entry(&ActivityEntry {
            start_time: midnight_today.with_timezone(&Utc),
            end_time: midnight_today.with_timezone(&Utc) + TimeDelta::hours(1),
            title: "Code title".to_string(),
            process_path: PathBuf::from("C:\\Code\\Code.exe"),
            app_name: "Code".to_string(),
            is_idle: false,
            is_audio_playing: false,
        })
        .unwrap();

        // `quiet = false` explicitly: the real database does not care
        // about the machine's wall clock, and the gate itself is
        // unit-tested above.
        let due = daily_summary_due(&db, now, false).unwrap();
        assert_eq!(due.total_ms, 2 * 3_600_000, "yesterday's two hours only");
        assert_eq!(due.day_label, summary_day_label(yesterday));

        // Every later tick: claimed, so quiet.
        assert!(daily_summary_due(&db, now, false).is_none());
    }
}
