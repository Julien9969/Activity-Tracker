use crate::database::DbState;
use crate::shared::structs::ActivityEntry;
use active_win_pos_rs::{get_active_window, ActiveWindow};
use chrono::{DateTime, TimeDelta, Utc};
use system_idle_time::get_idle_time;
use tokio::time::{interval, Duration};
use tracing::{debug, error, info, trace};

use tauri::{AppHandle, Emitter, EventTarget, Manager};

use super::audio::get_audio_playing_apps;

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

pub async fn run_collector(app: AppHandle) {
    let db = app.state::<DbState>();
    let mut ticker = interval(Duration::from_secs(5));

    loop {
        ticker.tick().await;

        let Some(is_idle) = is_user_idle() else {
            continue;
        };
        let Some(window_infos) = get_active_window_infos() else {
            continue;
        };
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

        // Scoped so the mutex guard is released before the match arms lock again.
        let latest = db.lock().unwrap().get_latest_entry();
        // One timestamp per tick, taken after the DB read so the gap check
        // includes any read latency (larger gap → new session, never phantom
        // time). The gap check and both written times derive from it.
        let now = Utc::now();
        let entry = match latest {
            Ok(Some(mut entry))
                if should_extend_session(
                    &entry,
                    &window_infos.app_name,
                    is_idle,
                    is_audio_playing,
                ) && is_time_continuous(entry.end_time, now, SESSION_GAP_TOLERANCE) =>
            {
                entry.end_time = next_session_end(now, entry.end_time);
                if let Err(e) = db.lock().unwrap().update_latest_entry(&entry) {
                    error!("Error updating latest entry: {}", e);
                }
                info!("Updated latest entry: {}", entry);
                entry
            }
            Ok(previous) => {
                // New session: first sample ever, state change, or a gap too
                // large to be one continuous activity (sleep, hibernate,
                // shutdown, crash, long lock) — the gap counts for nothing.
                // `next_session_start` guarantees the new row starts strictly
                // after the previous one's end: no overlap, and no ties on
                // `start_time` (which `update_latest_entry` keys on) even
                // when the clock steps backwards.
                let start_time = next_session_start(now, previous.map(|entry| entry.end_time));
                let entry = ActivityEntry {
                    start_time,
                    end_time: start_time,
                    title: window_infos.title,
                    process_path: window_infos.process_path,
                    app_name: window_infos.app_name,
                    is_idle,
                    is_audio_playing,
                };
                if let Err(e) = db.lock().unwrap().insert_activity_entry(&entry) {
                    error!("Error inserting activity entry: {}", e);
                    continue;
                }
                info!("Inserted new entry: {}", entry);
                entry
            }
            Err(e) => {
                error!("Error getting latest entry: {}", e);
                continue;
            }
        };

        send_status(&app, entry);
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

fn is_user_idle() -> Option<bool> {
    match get_idle_time() {
        Ok(idle_time) => {
            trace!("Idle time: {} ms", idle_time.as_millis());
            Some(idle_time.as_secs() > 10) // TODO make this threshold configurable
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
        is_time_continuous, next_session_end, next_session_start, should_extend_session,
        SESSION_GAP_TOLERANCE,
    };
    use crate::shared::structs::ActivityEntry;
    use chrono::{TimeDelta, TimeZone, Utc};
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
}
