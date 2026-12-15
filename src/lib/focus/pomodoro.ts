// Roadmap item 36: the Pomodoro-style focus session state machine.
//
// Pure module — no timers, no DOM, no IPC. The focus page drives
// `tick` from its own heartbeat and passes `Date.now()`, so every
// transition is unit-testable with an injected clock.
//
// Deliberate simplifications (recorded in DECISIONS.md):
//
// - **One transition per tick.** If a phase elapses while the tab is
//   in the background, the next phase starts from `now` instead of
//   chaining catch-up transitions. The timer may drift a few minutes
//   after a long absence; for a nudge timer that beats simulating
//   phases nobody watched.
// - **No persistence.** The state lives in memory only; navigating
//   away and back (or reloading) starts a fresh run. A schema or
//   storage change for an ephemeral timer was judged not worth it.
// - **Fixed classic durations.** 25/5 with a 15-minute long break
//   every 4th focus — the same stance as the break-reminder
//   threshold (item 35): the acceptance asks for tested logic, not
//   configurability, and Settings has no focus fields yet.

export const FOCUS_MINUTES = 25;
export const SHORT_BREAK_MINUTES = 5;
export const LONG_BREAK_MINUTES = 15;

/** A long break replaces the short one after every Nth completed focus. */
export const LONG_BREAK_EVERY = 4;

export const FOCUS_MS = FOCUS_MINUTES * 60_000;
export const SHORT_BREAK_MS = SHORT_BREAK_MINUTES * 60_000;
export const LONG_BREAK_MS = LONG_BREAK_MINUTES * 60_000;

export type FocusPhase = "idle" | "focus" | "short-break" | "long-break";

export interface FocusState {
  phase: FocusPhase;
  /** Epoch milliseconds at which the current phase ends; `null` when idle. */
  phaseEndsAt: number | null;
  /** Focus sessions completed in the current run; `stopFocus` resets it. */
  completedFocus: number;
}

/** The idle state: nothing running, nothing completed. */
export function initialFocusState(): FocusState {
  return { phase: "idle", phaseEndsAt: null, completedFocus: 0 };
}

/**
 * Starts (or restarts) a focus run. A no-op unless idle — pressing
 * start twice must not reset an in-flight phase.
 */
export function startFocus(state: FocusState, now: number): FocusState {
  if (state.phase !== "idle") return state;
  return {
    phase: "focus",
    phaseEndsAt: now + FOCUS_MS,
    completedFocus: state.completedFocus,
  };
}

/**
 * Advances the machine to `now`. Returns the same state when idle or
 * before the phase end; at or past the end (the boundary is inclusive)
 * it transitions: a finished focus counts as completed and is followed
 * by a long break every `LONG_BREAK_EVERY`-th completion, otherwise by
 * a short break; a finished break goes straight back to focus. The new
 * phase is measured from `now` (see the one-transition note above).
 */
export function tick(state: FocusState, now: number): FocusState {
  if (state.phase === "idle" || state.phaseEndsAt === null) return state;
  if (now < state.phaseEndsAt) return state;

  if (state.phase === "focus") {
    const completedFocus = state.completedFocus + 1;
    const long = completedFocus % LONG_BREAK_EVERY === 0;
    return {
      phase: long ? "long-break" : "short-break",
      phaseEndsAt: now + (long ? LONG_BREAK_MS : SHORT_BREAK_MS),
      completedFocus,
    };
  }

  return {
    phase: "focus",
    phaseEndsAt: now + FOCUS_MS,
    completedFocus: state.completedFocus,
  };
}

/** Ends the run entirely, back to idle with the counter reset. */
export function stopFocus(): FocusState {
  return initialFocusState();
}

/**
 * Jumps to the next phase without waiting. Skipping a **focus** does
 * not count it as completed (the session was not honoured); skipping a
 * break goes back to focus. No-op when idle.
 */
export function skipPhase(state: FocusState, now: number): FocusState {
  if (state.phase === "idle") return state;
  if (state.phase === "focus") {
    return {
      phase: "short-break",
      phaseEndsAt: now + SHORT_BREAK_MS,
      completedFocus: state.completedFocus,
    };
  }
  return {
    phase: "focus",
    phaseEndsAt: now + FOCUS_MS,
    completedFocus: state.completedFocus,
  };
}

/** Milliseconds left in the current phase, clamped at zero; 0 when idle. */
export function remainingMs(state: FocusState, now: number): number {
  if (state.phaseEndsAt === null) return 0;
  return Math.max(0, state.phaseEndsAt - now);
}

/** Countdown text as `m:ss`, rounded up so a fresh phase shows its full length. */
export function formatDuration(ms: number): string {
  const totalSeconds = Math.ceil(ms / 1000);
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

/** Human-readable phase name for the page header. */
export function phaseLabel(phase: FocusPhase): string {
  switch (phase) {
    case "idle":
      return "Not focusing";
    case "focus":
      return "Focus";
    case "short-break":
      return "Short break";
    case "long-break":
      return "Long break";
  }
}