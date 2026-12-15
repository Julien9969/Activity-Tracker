import { describe, expect, it } from "vitest";
import {
  FOCUS_MS,
  formatDuration,
  initialFocusState,
  LONG_BREAK_EVERY,
  LONG_BREAK_MS,
  phaseLabel,
  remainingMs,
  SHORT_BREAK_MS,
  skipPhase,
  startFocus,
  stopFocus,
  tick,
  type FocusState,
} from "./pomodoro";

// A fixed wall clock: the machine takes `now` as an argument everywhere,
// so no real time is involved in any assertion below.
const T0 = Date.UTC(2026, 0, 1, 9, 0, 0);

function running(): FocusState {
  return startFocus(initialFocusState(), T0);
}

describe("startFocus", () => {
  it("starts a focus phase measured from now", () => {
    const state = running();
    expect(state.phase).toBe("focus");
    expect(state.phaseEndsAt).toBe(T0 + FOCUS_MS);
    expect(state.completedFocus).toBe(0);
  });

  it("is a no-op while a run is in flight", () => {
    const state = running();
    // Pressing start twice (or mid-break) must not reset the phase.
    const again = startFocus(state, T0 + 1000);
    expect(again).toBe(state);
    const midBreak = tick(state, T0 + FOCUS_MS);
    expect(startFocus(midBreak, T0 + FOCUS_MS)).toBe(midBreak);
  });
});

describe("tick", () => {
  it("is a no-op when idle", () => {
    const idle = initialFocusState();
    expect(tick(idle, T0 + 10 * FOCUS_MS)).toBe(idle);
  });

  it("is a no-op before the phase end", () => {
    const state = running();
    const before = tick(state, T0 + FOCUS_MS - 1);
    expect(before).toBe(state);
  });

  it("transitions to a short break at the exact boundary", () => {
    const state = running();
    const next = tick(state, T0 + FOCUS_MS);
    expect(next.phase).toBe("short-break");
    expect(next.phaseEndsAt).toBe(T0 + FOCUS_MS + SHORT_BREAK_MS);
    expect(next.completedFocus).toBe(1);
  });

  it("cycles focus → short break → focus", () => {
    const breakStart = T0 + FOCUS_MS;
    const focusStart = breakStart + SHORT_BREAK_MS;
    const state = tick(tick(running(), breakStart), focusStart);
    expect(state.phase).toBe("focus");
    expect(state.phaseEndsAt).toBe(focusStart + FOCUS_MS);
    // The completed count rides along untouched.
    expect(state.completedFocus).toBe(1);
  });

  it("swaps in a long break every fourth completed focus", () => {
    let state = running();
    let now = T0;
    // Focus 1 → short break; focus 2 → short break; focus 3 → short break.
    for (let i = 0; i < 3; i++) {
      now += FOCUS_MS;
      state = tick(state, now);
      expect(state.phase).toBe("short-break");
      expect(state.completedFocus).toBe(i + 1);
      now += SHORT_BREAK_MS;
      state = tick(state, now);
      expect(state.phase).toBe("focus");
    }
    // The fourth completion gets the long break.
    now += FOCUS_MS;
    state = tick(state, now);
    expect(state.phase).toBe("long-break");
    expect(state.phaseEndsAt).toBe(now + LONG_BREAK_MS);
    expect(state.completedFocus).toBe(LONG_BREAK_EVERY);

    // And the cycle continues: after the long break, focus again.
    now += LONG_BREAK_MS;
    state = tick(state, now);
    expect(state.phase).toBe("focus");
  });

  it("advances only one phase no matter how far now jumps", () => {
    // A long background absence: the documented one-transition rule —
    // the next phase is measured from `now`, not chained through the
    // phases nobody watched.
    const state = tick(running(), T0 + 10 * FOCUS_MS);
    expect(state.phase).toBe("short-break");
    expect(state.completedFocus).toBe(1);
    expect(state.phaseEndsAt).toBe(T0 + 10 * FOCUS_MS + SHORT_BREAK_MS);
  });
});

describe("stopFocus", () => {
  it("returns to idle and resets the counter", () => {
    // Complete two foci (and their breaks), then stop.
    let state = tick(running(), T0 + FOCUS_MS);
    state = tick(state, T0 + FOCUS_MS + SHORT_BREAK_MS + FOCUS_MS);
    state = tick(state, T0 + 2 * FOCUS_MS + SHORT_BREAK_MS + FOCUS_MS);
    expect(state.completedFocus).toBe(2);

    const stopped = stopFocus();
    expect(stopped).toEqual(initialFocusState());
    expect(stopped.phase).toBe("idle");
    expect(stopped.phaseEndsAt).toBeNull();
    expect(stopped.completedFocus).toBe(0);
  });
});

describe("skipPhase", () => {
  it("skips a focus into a short break without counting it", () => {
    const state = skipPhase(running(), T0 + 60_000);
    expect(state.phase).toBe("short-break");
    expect(state.phaseEndsAt).toBe(T0 + 60_000 + SHORT_BREAK_MS);
    expect(state.completedFocus).toBe(0);
  });

  it("skips a break back into focus", () => {
    const inBreak = tick(running(), T0 + FOCUS_MS);
    const state = skipPhase(inBreak, T0 + FOCUS_MS + 1000);
    expect(state.phase).toBe("focus");
    expect(state.phaseEndsAt).toBe(T0 + FOCUS_MS + 1000 + FOCUS_MS);
    expect(state.completedFocus).toBe(1);
  });

  it("skips a long break back into focus without touching the count", () => {
    // Four completions earn the long break (same walk as the
    // every-fourth-cycle tick test), then skipping it returns to focus.
    let state = running();
    let now = T0;
    for (let i = 0; i < 3; i++) {
      now += FOCUS_MS;
      state = tick(state, now);
      now += SHORT_BREAK_MS;
      state = tick(state, now);
    }
    now += FOCUS_MS;
    state = tick(state, now);
    expect(state.phase).toBe("long-break");

    const skipped = skipPhase(state, now + 1000);
    expect(skipped.phase).toBe("focus");
    expect(skipped.phaseEndsAt).toBe(now + 1000 + FOCUS_MS);
    expect(skipped.completedFocus).toBe(LONG_BREAK_EVERY);
  });

  it("is a no-op when idle", () => {
    const idle = initialFocusState();
    expect(skipPhase(idle, T0)).toBe(idle);
  });
});

describe("remainingMs", () => {
  it("counts down and clamps at zero", () => {
    const state = running();
    expect(remainingMs(state, T0)).toBe(FOCUS_MS);
    expect(remainingMs(state, T0 + 60_000)).toBe(FOCUS_MS - 60_000);
    expect(remainingMs(state, T0 + FOCUS_MS)).toBe(0);
    expect(remainingMs(state, T0 + 99 * FOCUS_MS)).toBe(0);
  });

  it("is zero when idle", () => {
    expect(remainingMs(initialFocusState(), T0)).toBe(0);
  });
});

describe("formatDuration", () => {
  it("renders m:ss with seconds padded", () => {
    expect(formatDuration(FOCUS_MS)).toBe("25:00");
    expect(formatDuration(65_000)).toBe("1:05");
    expect(formatDuration(90_000)).toBe("1:30");
    expect(formatDuration(0)).toBe("0:00");
  });

  it("rounds partial seconds up, so a fresh phase shows its full length", () => {
    expect(formatDuration(FOCUS_MS - 1)).toBe("25:00");
    expect(formatDuration(1)).toBe("0:01");
    expect(formatDuration(500)).toBe("0:01");
  });
});

describe("phaseLabel", () => {
  it("names every phase", () => {
    expect(phaseLabel("idle")).toBe("Not focusing");
    expect(phaseLabel("focus")).toBe("Focus");
    expect(phaseLabel("short-break")).toBe("Short break");
    expect(phaseLabel("long-break")).toBe("Long break");
  });
});