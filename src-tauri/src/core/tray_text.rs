//! Tray tooltip text generation (roadmap item 40).
//!
//! The tray tooltip shows today's recorded total and the current tracking
//! state. Both strings come from the pure functions here — no database,
//! no wall clock, no tray needed — so every wording choice is unit-tested
//! with a fake clock, exactly like the pause state itself. The actual
//! rendering of the tray icon and tooltip is a manual check
//! (`MANUAL_CHECKS.md`), never claimed by these tests.

/// Formats a duration in milliseconds as a compact tooltip string: whole
/// minutes below an hour (`45m`), `Xh Ym` above it (`2h 15m`). Negative
/// input clamps to `0m` — a tooltip never shows a negative total.
pub fn format_duration_short(ms: i64) -> String {
    let total_minutes = (ms / 60_000).max(0);
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// The tray tooltip for `now_ms` (roadmap item 40).
///
/// # Arguments
/// * `total_ms` — total recorded time today, in ms
/// * `is_paused` — [`PauseState::is_paused`](crate::core::pause::PauseState::is_paused)
///   at `now_ms`
/// * `snoozed_until_ms` — [`PauseState::snoozed_until`](crate::core::pause::PauseState::snoozed_until)
///   at `now_ms`; `0` means no snooze is pending
/// * `now_ms` — the current time in Unix ms, injected so the tests run
///   against a fake clock
///
/// # Wording
/// - recording: `Activity Tracker — 2h 15m recorded today`
/// - paused: `Activity Tracker — Paused`
/// - snoozed: `Activity Tracker — Snoozed, 12m left` (or
///   `… less than a minute left` under one minute; an expired snooze
///   combined with a manual pause falls back to `Paused`)
pub fn tray_tooltip(total_ms: i64, is_paused: bool, snoozed_until_ms: i64, now_ms: i64) -> String {
    const PREFIX: &str = "Activity Tracker";

    if is_paused {
        if snoozed_until_ms > now_ms {
            let remaining_ms = snoozed_until_ms - now_ms;
            if remaining_ms < 60_000 {
                return format!("{PREFIX} — Snoozed, less than a minute left");
            }
            return format!(
                "{PREFIX} — Snoozed, {} left",
                format_duration_short(remaining_ms)
            );
        }
        return format!("{PREFIX} — Paused");
    }

    format!(
        "{PREFIX} — {} recorded today",
        format_duration_short(total_ms)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fixed fake "now" in Unix ms; every tooltip test injects it, so
    /// nothing here depends on the wall clock.
    const NOW: i64 = 1_700_000_000_000;
    const MINUTE_MS: i64 = 60_000;

    #[test]
    fn duration_short_rounds_down_to_minutes() {
        assert_eq!(format_duration_short(0), "0m");
        assert_eq!(format_duration_short(59_999), "0m");
        assert_eq!(format_duration_short(MINUTE_MS), "1m");
        assert_eq!(format_duration_short(90_000), "1m");
        assert_eq!(format_duration_short(59 * MINUTE_MS), "59m");
    }

    #[test]
    fn duration_short_switches_to_hours_above_an_hour() {
        assert_eq!(format_duration_short(60 * MINUTE_MS), "1h 0m");
        assert_eq!(format_duration_short(5_400_000), "1h 30m");
        assert_eq!(format_duration_short(9_000_000), "2h 30m");
    }

    #[test]
    fn duration_short_clamps_negative_input() {
        assert_eq!(format_duration_short(-5), "0m");
        assert_eq!(format_duration_short(-90 * MINUTE_MS), "0m");
    }

    #[test]
    fn duration_short_has_no_day_rollover() {
        // A marathon day over 24 h keeps its hour count — the tooltip is
        // a running total, not a clock face.
        assert_eq!(format_duration_short(25 * 60 * MINUTE_MS), "25h 0m");
    }

    #[test]
    fn tooltip_shows_today_s_total_while_recording() {
        assert_eq!(
            tray_tooltip(5_400_000, false, 0, NOW),
            "Activity Tracker — 1h 30m recorded today"
        );
    }

    #[test]
    fn tooltip_shows_zero_total() {
        assert_eq!(
            tray_tooltip(0, false, 0, NOW),
            "Activity Tracker — 0m recorded today"
        );
    }

    #[test]
    fn tooltip_shows_paused() {
        assert_eq!(
            tray_tooltip(5_400_000, true, 0, NOW),
            "Activity Tracker — Paused"
        );
    }

    #[test]
    fn tooltip_shows_snooze_countdown() {
        assert_eq!(
            tray_tooltip(5_400_000, true, NOW + 12 * MINUTE_MS, NOW),
            "Activity Tracker — Snoozed, 12m left"
        );
        assert_eq!(
            tray_tooltip(5_400_000, true, NOW + 90 * MINUTE_MS, NOW),
            "Activity Tracker — Snoozed, 1h 30m left"
        );
    }

    #[test]
    fn tooltip_snooze_under_a_minute_says_less_than_a_minute() {
        assert_eq!(
            tray_tooltip(0, true, NOW + 30_000, NOW),
            "Activity Tracker — Snoozed, less than a minute left"
        );
    }

    #[test]
    fn a_full_minute_of_snooze_still_shows_one_minute() {
        // The "less than a minute" branch is strictly below 60 s; exactly
        // one minute left is a whole minute.
        assert_eq!(
            tray_tooltip(0, true, NOW + MINUTE_MS, NOW),
            "Activity Tracker — Snoozed, 1m left"
        );
    }

    #[test]
    fn a_future_snooze_deadline_is_ignored_while_recording() {
        // Defensive: production never passes a future deadline with
        // `is_paused == false`, but if it ever did, the recording wording
        // must win — the countdown branch is gated on `is_paused`.
        assert_eq!(
            tray_tooltip(5_400_000, false, NOW + 15 * MINUTE_MS, NOW),
            "Activity Tracker — 1h 30m recorded today"
        );
    }

    #[test]
    fn an_expired_snooze_with_a_manual_pause_falls_back_to_paused() {
        // The snooze deadline passed but the manual pause still holds:
        // `is_paused` is true and the countdown is gone, so the tooltip
        // must not claim a snooze.
        assert_eq!(
            tray_tooltip(0, true, NOW - 1, NOW),
            "Activity Tracker — Paused"
        );
        assert_eq!(tray_tooltip(0, true, NOW, NOW), "Activity Tracker — Paused");
    }
}
