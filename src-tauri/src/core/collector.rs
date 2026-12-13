use crate::database::{Database, DbState};
use crate::shared::structs::{ActivityEntry, Settings};
use active_win_pos_rs::{get_active_window, ActiveWindow};
use chrono::{DateTime, TimeDelta, Utc};
use std::path::PathBuf;
use system_idle_time::get_idle_time;
use tokio::time::{interval, Duration};
use tracing::{debug, error, info, trace};

use tauri::{AppHandle, Emitter, EventTarget, Manager};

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
    let is_fullscreen = is_active_window_fullscreen(&window_infos.window_id);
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

pub async fn run_collector(app: AppHandle) {
    let db = app.state::<DbState>();
    // Roadmap item 9: the same pause state the tray menu toggles.
    let pause = app.state::<PauseState>();
    let mut ticker = interval(Duration::from_secs(5));
    let mut was_paused = false;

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
        classify_idle, collect_tick, counts_as_active, is_excluded, is_time_continuous,
        next_session_end, next_session_start, should_extend_session, ActivityStore, Sample,
        SESSION_GAP_TOLERANCE,
    };
    use crate::database::Database;
    use crate::shared::structs::{ActivityEntry, Settings};
    use chrono::{TimeDelta, TimeZone, Utc};
    use std::cell::Cell;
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
        // sample_env("Spotify") has app_name "Spotify", stem "Spotify"
        // and file name "Spotify.exe": all three spellings match, in
        // either case.
        assert!(is_excluded(
            &sample_env("Spotify"),
            &Settings {
                excluded_apps: vec!["SPOTIFY.EXE".to_string()],
                ..Default::default()
            }
        ));
        assert!(is_excluded(
            &sample_env("Spotify"),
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
}
