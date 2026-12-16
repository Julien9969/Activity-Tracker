<script lang="ts">
  import { Button } from "$lib/components/ui/button";
  import * as Card from "$lib/components/ui/card";
  import { Play, SkipForward, Square, Timer, TriangleAlert } from "@lucide/svelte";
  import { isDistractingActivity } from "$lib/focus/warning";
  import {
    FOCUS_MINUTES,
    formatDuration,
    initialFocusState,
    LONG_BREAK_EVERY,
    LONG_BREAK_MINUTES,
    phaseLabel,
    remainingMs,
    SHORT_BREAK_MINUTES,
    skipPhase,
    startFocus,
    stopFocus,
    tick,
    type FocusState,
  } from "$lib/focus/pomodoro";
  import {
    currentActivity,
    currentActivityError,
    refreshCurrentActivity,
  } from "$lib/services/activityDataService";

  // Roadmap item 36: Pomodoro focus timer with a distracting-app warning.
  //
  // The state machine is the pure module in $lib/focus/pomodoro.ts; a
  // 1 s heartbeat drives `tick` so every transition is testable in
  // isolation. While a run is active the page polls the collector's
  // newest activity every 5 s (matching the collector's own tick), and
  // the warning fires — during focus phases only — when the app in
  // front belongs to a "distracting" category. Breaks are for stepping
  // away, so a distracting app during a break is not nagged about.

  const HEARTBEAT_MS = 1000;
  const POLL_INTERVAL_MS = 5000;

  let focus = $state<FocusState>(initialFocusState());
  let now = $state(Date.now());

  const running = $derived(focus.phase !== "idle");
  const distracting = $derived(
    focus.phase === "focus" && isDistractingActivity($currentActivity)
  );

  $effect(() => {
    const interval = setInterval(() => {
      // An idle page has no countdown to advance: skipping the state
      // writes keeps it from re-rendering once per second for nothing.
      if (focus.phase === "idle") return;
      now = Date.now();
      focus = tick(focus, now);
    }, HEARTBEAT_MS);
    return () => clearInterval(interval);
  });

  $effect(() => {
    // Poll only while a run is active: idle means nobody is focusing,
    // and hitting the database every 5 s for an unused answer would be
    // waste. The first refresh happens immediately so the warning can
    // appear the moment a session starts.
    if (focus.phase === "idle") return;
    void refreshCurrentActivity();
    const interval = setInterval(
      () => void refreshCurrentActivity(),
      POLL_INTERVAL_MS
    );
    return () => clearInterval(interval);
  });

  function start(): void {
    // A fresh run starts clean: the activity stores are global and
    // survive navigation, so drop the previous run's snapshot and poll
    // error before the immediate refresh repopulates them.
    currentActivity.set(null);
    currentActivityError.set("");
    // Sync the display clock with the phase boundary in the same instant,
    // so a fresh phase never renders one second too long (the heartbeat
    // can lag Date.now() by up to a second).
    now = Date.now();
    focus = startFocus(focus, now);
  }

  function stop(): void {
    currentActivity.set(null);
    currentActivityError.set("");
    focus = stopFocus();
  }

  function skip(): void {
    now = Date.now();
    focus = skipPhase(focus, now);
  }
</script>

<main class="flex flex-1 flex-col gap-4 p-4 md:p-6">
  <header class="flex flex-col gap-1">
    <h1 class="text-2xl font-semibold tracking-tight">Focus</h1>
    <p class="text-sm text-muted-foreground">
      Pomodoro timer — {FOCUS_MINUTES}-minute focus,
      {SHORT_BREAK_MINUTES}-minute breaks and a {LONG_BREAK_MINUTES}-minute
      long break every {LONG_BREAK_EVERY} sessions.
    </p>
  </header>

  <Card.Root class="mx-auto w-full max-w-xl">
    <Card.Header>
      <Card.Title class="flex items-center gap-2">
        <Timer class="size-5" />
        {phaseLabel(focus.phase)}
      </Card.Title>
      <Card.Description>
        {#if running}
          Sessions completed this run: {focus.completedFocus}
        {:else}
          Start a session to begin a focus run. The timer lives in memory —
          leaving this page stops it.
        {/if}
      </Card.Description>
    </Card.Header>
    <Card.Content class="flex flex-col items-center gap-4">
      <p class="text-6xl font-semibold tabular-nums" aria-label="Time remaining">
        {formatDuration(remainingMs(focus, now))}
      </p>

      <div class="flex items-center gap-2">
        {#if running}
          <Button onclick={skip}>
            <SkipForward class="size-4" />
            {focus.phase === "focus" ? "Skip focus" : "Skip break"}
          </Button>
          <Button variant="outline" onclick={stop}>
            <Square class="size-4" />
            Stop
          </Button>
        {:else}
          <Button onclick={start}>
            <Play class="size-4" />
            Start focus session
          </Button>
        {/if}
      </div>

      {#if distracting}
        <div
          role="alert"
          class="flex items-center gap-2 rounded-lg border border-destructive/50 bg-destructive/10 px-3 py-2 text-sm text-destructive"
        >
          <TriangleAlert class="size-4 shrink-0" />
          <span>
            Distracting app open: <strong>{$currentActivity?.appName}</strong>
            {#if $currentActivity?.categoryName}
              ({$currentActivity.categoryName})
            {/if}
            — get back to your focus session.
          </span>
        </div>
      {/if}

      {#if running && $currentActivityError}
        <p class="text-sm text-muted-foreground">
          Could not check the current app: {$currentActivityError}
        </p>
      {/if}
    </Card.Content>
  </Card.Root>
</main>