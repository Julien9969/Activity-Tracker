import { describe, expect, it } from "vitest";
import type { ActivityEntry } from "$lib/shared/structs";
import { initialIdleRunState, nextIdleRunState } from "./idlePrompt";

function event(overrides: Partial<ActivityEntry> = {}): ActivityEntry {
  return {
    startTime: new Date("2026-12-13T10:00:00Z"),
    endTime: new Date("2026-12-13T10:05:00Z"),
    title: "Some window",
    processPath: "C:\\Program Files\\Code\\code.exe",
    appName: "Code",
    isIdle: false,
    isAudioPlaying: false,
    ...overrides,
  };
}

describe("nextIdleRunState", () => {
  it("never prompts when the first event ever is active", () => {
    const { state, prompt } = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: false }),
    );
    expect(prompt).toBeNull();
    expect(state.idleRunStart).toBeNull();
  });

  it("starts a run on the first idle event without prompting", () => {
    const { state, prompt } = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    );
    expect(prompt).toBeNull();
    expect(state.idleRunStart).toEqual(new Date("2026-12-13T10:00:00Z"));
  });

  it("keeps the first idle event's start across consecutive idle events", () => {
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:05:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:10:00Z") }),
    ).state;
    expect(state.idleRunStart).toEqual(new Date("2026-12-13T10:00:00Z"));
  });

  it("prompts on the first active event after an idle run, with the run's bounds", () => {
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    ).state;
    const result = nextIdleRunState(
      state,
      event({
        isIdle: false,
        startTime: new Date("2026-12-13T10:30:00Z"),
        appName: "Firefox",
      }),
    );
    expect(result.prompt).toEqual({
      awayStart: new Date("2026-12-13T10:00:00Z"),
      returnedAt: new Date("2026-12-13T10:30:00Z"),
      appName: "Firefox",
    });
    expect(result.state.idleRunStart).toBeNull();
  });

  it("resets after a prompt, so a later active event does not re-prompt", () => {
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:30:00Z") }),
    ).state;
    const result = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:35:00Z") }),
    );
    expect(result.prompt).toBeNull();
  });

  it("prompts again for a second idle run", () => {
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:30:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: true, startTime: new Date("2026-12-13T11:00:00Z") }),
    ).state;
    const result = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T11:20:00Z") }),
    );
    expect(result.prompt).toEqual({
      awayStart: new Date("2026-12-13T11:00:00Z"),
      returnedAt: new Date("2026-12-13T11:20:00Z"),
      appName: "Code",
    });
  });

  it("parses the RFC3339 strings the runtime payload actually carries", () => {
    // The Tauri event serializes `DateTime<Utc>` as an RFC3339 string —
    // the `Date` type in `ActivityEntry` is a lie at runtime. The cast
    // reproduces that reality; the service must cope.
    const stringy = (iso: string) => iso as unknown as Date;
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: stringy("2026-12-13T10:00:00Z") }),
    ).state;
    expect(state.idleRunStart).toBeInstanceOf(Date);
    const result = nextIdleRunState(
      state,
      event({
        isIdle: false,
        startTime: stringy("2026-12-13T10:30:00Z"),
        appName: "Firefox",
      }),
    );
    expect(result.prompt).toEqual({
      awayStart: new Date("2026-12-13T10:00:00Z"),
      returnedAt: new Date("2026-12-13T10:30:00Z"),
      appName: "Firefox",
    });
  });

  it("suppresses the prompt when a later row of the run had audio playing", () => {
    // Audio-playing idle rows are already counted by the grouped totals
    // (the `is_audio_playing = 1` branch), so offering the same window
    // again would double-count the time.
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({
        isIdle: true,
        startTime: new Date("2026-12-13T10:05:00Z"),
        isAudioPlaying: true,
      }),
    ).state;
    expect(state.runHadAudio).toBe(true);
    const result = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:30:00Z") }),
    );
    expect(result.prompt).toBeNull();
    expect(result.state.idleRunStart).toBeNull();
  });

  it("marks the run from the very first idle event when it already has audio", () => {
    let state = nextIdleRunState(
      initialIdleRunState,
      event({
        isIdle: true,
        startTime: new Date("2026-12-13T10:00:00Z"),
        isAudioPlaying: true,
      }),
    ).state;
    expect(state.runHadAudio).toBe(true);
    const result = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:30:00Z") }),
    );
    expect(result.prompt).toBeNull();
  });

  it("still prompts for a later audio-free run after a suppressed audio run", () => {
    let state = nextIdleRunState(
      initialIdleRunState,
      event({
        isIdle: true,
        startTime: new Date("2026-12-13T10:00:00Z"),
        isAudioPlaying: true,
      }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:30:00Z") }),
    ).state;
    // The audio run ended without a prompt; the flag must not leak.
    expect(state.runHadAudio).toBe(false);
    state = nextIdleRunState(
      state,
      event({ isIdle: true, startTime: new Date("2026-12-13T11:00:00Z") }),
    ).state;
    const result = nextIdleRunState(
      state,
      event({
        isIdle: false,
        startTime: new Date("2026-12-13T11:20:00Z"),
        appName: "Firefox",
      }),
    );
    expect(result.prompt).toEqual({
      awayStart: new Date("2026-12-13T11:00:00Z"),
      returnedAt: new Date("2026-12-13T11:20:00Z"),
      appName: "Firefox",
    });
  });

  it("ignores events whose timestamp is malformed", () => {
    const bad = "not-a-date" as unknown as Date;
    const start = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: bad }),
    );
    expect(start.prompt).toBeNull();
    expect(start.state.idleRunStart).toBeNull();

    // An active event with a malformed timestamp cannot bound a prompt,
    // but it leaves an in-progress run intact for the next valid event.
    let state = nextIdleRunState(
      initialIdleRunState,
      event({ isIdle: true, startTime: new Date("2026-12-13T10:00:00Z") }),
    ).state;
    state = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: bad }),
    ).state;
    expect(state.idleRunStart).toEqual(new Date("2026-12-13T10:00:00Z"));
    const result = nextIdleRunState(
      state,
      event({ isIdle: false, startTime: new Date("2026-12-13T10:30:00Z") }),
    );
    expect(result.prompt).toEqual({
      awayStart: new Date("2026-12-13T10:00:00Z"),
      returnedAt: new Date("2026-12-13T10:30:00Z"),
      appName: "Code",
    });
  });
});