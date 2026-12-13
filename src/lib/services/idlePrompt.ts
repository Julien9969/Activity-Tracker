import type { ActivityEntry } from "$lib/shared/structs";

/**
 * Roadmap item 21: pure idle→active detection for the away-time label
 * prompt. The collector emits a `status-update` event for every tick it
 * persists; an idle *run* starts at the first idle event and ends at the
 * first active event that follows it (the collector only extends a session
 * while the idle flag holds, so the active event always opens a new
 * session — its `startTime` is the moment the user came back).
 *
 * The prompt is offered only when an observed idle run ends: an active
 * event with no run in progress (e.g. the first event the app ever sees)
 * has nothing to label and never prompts.
 *
 * A run that contained **audio-playing** rows is never offered: the
 * grouped totals already count those rows (the `is_audio_playing = 1`
 * branch of the grouping predicate), so a manual entry over the same
 * window would double-count the time. The user can still record it via
 * manual entries (roadmap item 20).
 *
 * The runtime payload carries RFC3339 strings even though `ActivityEntry`
 * declares `Date` — every timestamp goes through `new Date(...)` here, so
 * both shapes work. An unparseable timestamp makes the event inert (it
 * can neither start a run nor bound a prompt) rather than poisoning the
 * state with NaN.
 */

export type IdleRunState = {
  /** Start of the first idle event in the current run, or null if no run is in progress. */
  idleRunStart: Date | null;
  /** True once any event of the current run had audio playing. */
  runHadAudio: boolean;
};

export type AwayPrompt = {
  /** Start of the observed idle segment (first idle event's startTime). */
  awayStart: Date;
  /** When the user came back (the active event's startTime). */
  returnedAt: Date;
  /** The app the user returned to — the manual entry's app name. */
  appName: string;
};

export const initialIdleRunState: IdleRunState = {
  idleRunStart: null,
  runHadAudio: false,
};

/**
 * Folds one status event into the run state. Returns the next state and
 * the prompt to show (if any). Pure — no I/O, no stores, no clock.
 */
export function nextIdleRunState(
  state: IdleRunState,
  entry: ActivityEntry,
): { state: IdleRunState; prompt: AwayPrompt | null } {
  const startTime = new Date(entry.startTime);
  if (Number.isNaN(startTime.getTime())) {
    // A malformed timestamp can neither start a run nor bound a prompt;
    // the event is inert rather than NaN-poisoning the state.
    return { state, prompt: null };
  }

  if (entry.isIdle) {
    // The run starts at the *first* idle event: consecutive idle events
    // keep the original start, because the away time began there. Audio
    // rows inside the run only mark it — they suppress the prompt later.
    if (state.idleRunStart === null) {
      return {
        state: { idleRunStart: startTime, runHadAudio: entry.isAudioPlaying },
        prompt: null,
      };
    }
    return {
      state: { ...state, runHadAudio: state.runHadAudio || entry.isAudioPlaying },
      prompt: null,
    };
  }

  // An active event ends the run — but only if one was observed.
  if (state.idleRunStart === null) {
    return { state, prompt: null };
  }

  const prompt = state.runHadAudio
    ? null
    : {
        awayStart: state.idleRunStart,
        returnedAt: startTime,
        appName: entry.appName,
      };
  return { state: initialIdleRunState, prompt };
}