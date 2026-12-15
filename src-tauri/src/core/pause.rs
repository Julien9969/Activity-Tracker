//! In-memory pause state for the collector (roadmap item 9).
//!
//! Two independent signals can stop recording:
//! - a **manual pause** (tray → "Pause recording"), which lasts until the
//!   user resumes, and
//! - a **snooze** (tray → "Snooze" submenu), which expires on its own at
//!   `snoozed_until_ms`.
//!
//! The state is deliberately in-memory: restarting the app resumes
//! recording, because tracking is the product's default and a pause is a
//! temporary intent. `is_paused` takes the current time as a parameter so
//! the whole decision is pure and unit-tested with a fake clock — no
//! sleeping in tests. The collector consults it once per tick; while
//! paused it samples nothing and writes nothing, and the gaps a pause
//! leaves behind are handled by the existing (tested) session-gap logic.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::time::Duration;

#[derive(Default)]
pub struct PauseState {
    /// Set by a manual pause; cleared by `resume`.
    manual: AtomicBool,
    /// Unix milliseconds until an active snooze expires; `0` means no
    /// snooze is pending.
    snoozed_until_ms: AtomicI64,
}

impl PauseState {
    /// Pause recording indefinitely (tray → "Pause recording").
    pub fn pause(&self) {
        self.manual.store(true, Ordering::SeqCst);
    }

    /// Resume recording: clears both a manual pause and an active snooze.
    pub fn resume(&self) {
        self.manual.store(false, Ordering::SeqCst);
        self.snoozed_until_ms.store(0, Ordering::SeqCst);
    }

    /// Pause recording for `duration`, starting at `now_ms` (tray →
    /// "Snooze" submenu). A second snooze replaces the first expiry with
    /// `now_ms + duration` (it never extends it); `resume` cancels it.
    pub fn snooze(&self, duration: Duration, now_ms: i64) {
        let millis = i64::try_from(duration.as_millis()).unwrap_or(i64::MAX);
        self.snoozed_until_ms
            .store(now_ms.saturating_add(millis), Ordering::SeqCst);
    }

    /// Whether recording is paused at `now_ms`: a manual pause is always
    /// in effect, a snooze only until its expiry. The expiry boundary is
    /// exclusive — at exactly `snoozed_until_ms` recording has resumed.
    pub fn is_paused(&self, now_ms: i64) -> bool {
        self.manual.load(Ordering::SeqCst) || self.snoozed_until_ms.load(Ordering::SeqCst) > now_ms
    }

    /// The Unix ms the last snooze was set to expire at, or `0` when no
    /// snooze has ever been set. An *expired* snooze leaves its stale
    /// deadline in the field until `resume()` or a new `snooze()`
    /// overwrites it — callers comparing it against the current time
    /// (the tray tooltip does) tell an active snooze from a stale one.
    /// Roadmap item 40: the tray tooltip distinguishes a snooze countdown
    /// from a plain manual pause with this.
    pub fn snoozed_until(&self) -> i64 {
        self.snoozed_until_ms.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::PauseState;
    use std::time::Duration;

    /// A fixed fake "now" in Unix milliseconds; every test injects it, so
    /// nothing here depends on the wall clock or sleeps.
    const NOW: i64 = 1_700_000_000_000;
    const MINUTE_MS: i64 = 60 * 1_000;

    #[test]
    fn a_fresh_state_is_not_paused() {
        let state = PauseState::default();
        assert!(!state.is_paused(NOW));
    }

    #[test]
    fn a_manual_pause_lasts_until_resumed() {
        let state = PauseState::default();
        state.pause();
        assert!(state.is_paused(NOW));
        // A manual pause ignores the clock entirely: still paused a day later.
        assert!(state.is_paused(NOW + 24 * 60 * MINUTE_MS));
        state.resume();
        assert!(!state.is_paused(NOW));
    }

    #[test]
    fn a_snooze_expires_on_its_own() {
        let state = PauseState::default();
        state.snooze(Duration::from_secs(15 * 60), NOW);
        assert!(state.is_paused(NOW));
        assert!(state.is_paused(NOW + 15 * MINUTE_MS - 1));
        // The expiry boundary is exclusive: at exactly 15 minutes the
        // recording has resumed.
        assert!(!state.is_paused(NOW + 15 * MINUTE_MS));
        assert!(!state.is_paused(NOW + 16 * MINUTE_MS));
    }

    #[test]
    fn a_manual_pause_outlasts_an_expiring_snooze() {
        let state = PauseState::default();
        state.pause();
        state.snooze(Duration::from_secs(15 * 60), NOW);
        // The snooze expired, but the manual pause still holds.
        assert!(state.is_paused(NOW + 16 * MINUTE_MS));
    }

    #[test]
    fn resume_cancels_an_active_snooze() {
        let state = PauseState::default();
        state.snooze(Duration::from_secs(30 * 60), NOW);
        state.resume();
        assert!(!state.is_paused(NOW));
        assert!(!state.is_paused(NOW + 29 * MINUTE_MS));
    }

    #[test]
    fn snoozed_until_exposes_the_deadline_for_display() {
        // Roadmap item 40: the tray tooltip reads the raw deadline.
        let state = PauseState::default();
        assert_eq!(state.snoozed_until(), 0);
        state.snooze(Duration::from_secs(15 * 60), NOW);
        assert_eq!(state.snoozed_until(), NOW + 15 * MINUTE_MS);
        // A manual pause leaves the snooze field untouched (it may still
        // be in the future); only `resume` clears it.
        state.pause();
        assert_eq!(state.snoozed_until(), NOW + 15 * MINUTE_MS);
        state.resume();
        assert_eq!(state.snoozed_until(), 0);
    }

    #[test]
    fn a_second_snooze_replaces_the_first_expiry() {
        let state = PauseState::default();
        // Snooze 60 minutes, then re-snooze 15: the second call REPLACES
        // the deadline, it never extends it. (Snoozing short-then-long
        // would pass under a max-of-the-two implementation too.)
        state.snooze(Duration::from_secs(60 * 60), NOW);
        state.snooze(Duration::from_secs(15 * 60), NOW);
        assert!(state.is_paused(NOW));
        // 16 minutes in: the original 60-minute snooze is gone …
        assert!(!state.is_paused(NOW + 16 * MINUTE_MS));
        // … and nothing else holds the pause.
        assert!(!state.is_paused(NOW + 61 * MINUTE_MS));
    }
}
