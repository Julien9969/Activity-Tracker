<script lang="ts">
  import { Badge } from "$lib/components/ui/badge";
  import { Button } from "$lib/components/ui/button";
  import * as Card from "$lib/components/ui/card";
  import { AppWindow, Clock, Moon, ZoomIn, ZoomOut } from "@lucide/svelte";
  import CalendarInput from "$lib/components/Calendar-input.svelte";
  import RangePicker from "$lib/components/RangePicker.svelte";
  import {
    refreshTimeline,
    selectedRange,
    timelineError,
    timelineLoading,
    timelineSessions,
    type TimelineSession,
  } from "$lib/services/activityDataService";

  // Roadmap item 24: sessions come from the backend for the selected range
  // (reloaded whenever the range changes). Filters are client-side over the
  // loaded sessions; zoom scales the row height so long sessions read taller
  // without clipping their text.
  const ZOOM_MIN = 100;
  const ZOOM_MAX = 300;
  const ZOOM_STEP = 25;
  const ROW_MIN_PX = 88;
  const PX_PER_MINUTE = 0.75;

  let zoomLevel = $state(100);
  let appFilter = $state("all");
  let includeIdle = $state(true);
  let expandedKey = $state<string | null>(null);

  const apps = $derived(
    Array.from(new Set($timelineSessions.map((s) => s.appName))).sort()
  );

  const visibleSessions = $derived(
    $timelineSessions.filter(
      (s) =>
        (appFilter === "all" || s.appName === appFilter) &&
        (includeIdle || !s.isIdle)
    )
  );

  $effect(() => {
    // Reload on mount and on every range change (sidebar picker or the
    // page's own day picker); a new range clears the app filter.
    $selectedRange;
    appFilter = "all";
    expandedKey = null;
    void refreshTimeline();
  });

  function sessionKey(session: TimelineSession): string {
    // The row id keeps the key unique even when two sessions are identical
    // (the editing UI allows duplicate manual entries), so expanding one
    // never expands its twin.
    return `${session.id}-${session.startMs}-${session.endMs}-${session.appName}`;
  }

  function toggleDetails(key: string): void {
    expandedKey = expandedKey === key ? null : key;
  }

  function formatTime(ms: number): string {
    return new Date(ms).toLocaleTimeString(undefined, {
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }

  function formatDuration(ms: number): string {
    const totalMinutes = Math.round(ms / 60_000);
    if (totalMinutes < 1) return "<1m";
    const hours = Math.floor(totalMinutes / 60);
    const minutes = totalMinutes % 60;
    return hours > 0 ? `${hours}h ${minutes}m` : `${minutes}m`;
  }

  function rowMinHeight(session: TimelineSession): string {
    const durationMinutes = Math.max(
      (session.endMs - session.startMs) / 60_000,
      0
    );
    const scaled = durationMinutes * PX_PER_MINUTE * (zoomLevel / 100);
    // A single length, resolved with Math.max: a CSS max(a, b) inside the
    // interpolated style attribute does not survive Svelte's style handling.
    return `${Math.max(ROW_MIN_PX, scaled)}px`;
  }
</script>

<main class="flex-1 bg-background">
  <div class="mx-auto flex w-full max-w-6xl flex-col gap-6 px-6 py-6">
    <header
      class="flex flex-col gap-3 md:flex-row md:items-center md:justify-between"
    >
      <div class="space-y-1">
        <h1 class="text-2xl font-semibold tracking-tight">Timeline</h1>
        <p class="text-sm text-muted-foreground">
          Track the blocks of focus, research, and breaks across your day.
        </p>
      </div>
      <!-- Roadmap item 26: presets widen the range (anchored on today);
           the day picker next to it narrows or navigates one day at a
           time. Both drive the same selectedRange store. -->
      <div class="flex flex-wrap items-start justify-end gap-2">
        <RangePicker />
        <CalendarInput />
      </div>
    </header>

    <div class="flex flex-wrap items-center gap-2">
      <div class="inline-flex items-center gap-2 rounded-lg border bg-card p-1 shadow-sm">
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="Zoom out"
          disabled={zoomLevel <= ZOOM_MIN}
          onclick={() => (zoomLevel = Math.max(ZOOM_MIN, zoomLevel - ZOOM_STEP))}
        >
          <ZoomOut class="size-4" />
        </Button>
        <Badge
          variant="outline"
          class="rounded-md px-2 py-1 text-xs text-muted-foreground"
        >
          {zoomLevel}%
        </Badge>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label="Zoom in"
          disabled={zoomLevel >= ZOOM_MAX}
          onclick={() => (zoomLevel = Math.min(ZOOM_MAX, zoomLevel + ZOOM_STEP))}
        >
          <ZoomIn class="size-4" />
        </Button>
      </div>

      <label class="sr-only" for="app-filter">Filter by app</label>
      <select
        id="app-filter"
        class="h-9 rounded-lg border bg-card px-3 text-sm shadow-sm"
        bind:value={appFilter}
      >
        <option value="all">All apps</option>
        {#each apps as app}
          <option value={app}>{app}</option>
        {/each}
      </select>

      <Button
        variant={includeIdle ? "secondary" : "outline"}
        size="sm"
        aria-pressed={includeIdle}
        onclick={() => (includeIdle = !includeIdle)}
      >
        <Moon class="size-3.5" />
        Idle
      </Button>
    </div>

    <Card.Root class="flex min-h-130 flex-1 overflow-hidden">
      <Card.Header>
        <div class="flex flex-wrap items-center justify-between gap-3">
          <div>
            <Card.Title>Day Timeline</Card.Title>
            <Card.Description>
              Recorded sessions ordered by start time.
            </Card.Description>
          </div>
          <Badge variant="secondary" class="gap-1">
            <Clock class="size-3" />
            {visibleSessions.length} sessions
          </Badge>
        </div>
      </Card.Header>
      <Card.Content class="relative flex flex-1 flex-col gap-4 pb-6">
        {#if $timelineLoading && $timelineSessions.length === 0}
          <p class="py-12 text-center text-sm text-muted-foreground">
            Loading sessions…
          </p>
        {:else if $timelineError && $timelineSessions.length === 0}
          <p class="py-12 text-center text-sm text-destructive">
            {$timelineError}
          </p>
        {:else if visibleSessions.length === 0}
          <p class="py-12 text-center text-sm text-muted-foreground">
            {#if $timelineSessions.length === 0}
              No activity recorded for the selected day.
            {:else}
              No sessions match the current filters.
            {/if}
          </p>
        {:else}
          <div
            class="flex border-b border-border/60 pb-2 text-xs font-medium text-muted-foreground"
          >
            <div class="w-12 shrink-0 pr-1 text-right">Time</div>
            <div class="w-3 shrink-0"></div>
            <div class="flex flex-1 justify-between pl-3 px-4">
              <span>Application</span>
              <span>Duration</span>
            </div>
          </div>

          <div class="relative flex-1 pr-2">
            <!-- vertical line through the dot centers -->
            <div
              class="absolute left-[66px] top-0 h-full w-px -translate-x-1/2 bg-border/70"
            ></div>
            <div class="relative flex flex-col">
              {#each visibleSessions as session}
                <div
                  class="group relative flex gap-3"
                  style="min-height: {rowMinHeight(session)}"
                >
                  <div
                    class="w-12 shrink-0 pt-3 text-right font-mono text-xs text-muted-foreground group-hover:text-foreground"
                  >
                    {formatTime(session.startMs)}
                  </div>
                  <div class="flex w-3 shrink-0 justify-center">
                    <div
                      class={`mt-4 size-3 rounded-full ring-4 ring-background ${
                        session.isIdle
                          ? "bg-muted-foreground/60"
                          : "bg-primary"
                      }`}
                    ></div>
                  </div>
                  <div class="flex-1 pb-4">
                    <button
                      type="button"
                      class={`block w-full rounded-lg border p-3 text-left transition ${
                        session.isIdle
                          ? "border-dashed border-muted-foreground/40 bg-muted/40 opacity-80"
                          : "border-border bg-card hover:bg-muted/40"
                      }`}
                      aria-expanded={expandedKey === sessionKey(session)}
                      onclick={() => toggleDetails(sessionKey(session))}
                    >
                      <div class="flex items-center justify-between gap-3">
                        <div class="flex min-w-0 items-center gap-3">
                          <div
                            class={`flex h-10 w-10 shrink-0 items-center justify-center rounded-md border ${
                              session.isIdle
                                ? "border-border bg-muted/60"
                                : "border-border bg-muted"
                            }`}
                          >
                            {#if session.isIdle}
                              <Moon class="size-5 text-muted-foreground" />
                            {:else}
                              <AppWindow class="size-5 text-foreground" />
                            {/if}
                          </div>
                          <div class="min-w-0">
                            <span
                              class={`block truncate text-sm font-semibold ${
                                session.isIdle
                                  ? "italic text-muted-foreground"
                                  : ""
                              }`}
                            >
                              {session.appName}
                            </span>
                            <span
                              class="block truncate text-xs text-muted-foreground"
                            >
                              {session.title || "(no title)"}
                            </span>
                          </div>
                        </div>
                        <div class="flex shrink-0 items-center gap-2">
                          <Badge
                            variant="outline"
                            class="max-w-28 truncate font-normal"
                          >
                            {session.category}
                          </Badge>
                          <Badge
                            variant={session.isIdle ? "outline" : "secondary"}
                            class="min-w-18 justify-center font-mono text-xs"
                          >
                            {formatDuration(session.endMs - session.startMs)}
                          </Badge>
                        </div>
                      </div>
                    </button>
                    {#if expandedKey === sessionKey(session)}
                      <div
                        class="mt-2 rounded-lg border border-dashed bg-muted/30 p-3"
                      >
                        <dl class="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-xs">
                          <dt class="font-medium text-muted-foreground">
                            Start
                          </dt>
                          <dd class="font-mono">
                            {formatTime(session.startMs)}
                          </dd>
                          <dt class="font-medium text-muted-foreground">
                            End
                          </dt>
                          <dd class="font-mono">
                            {formatTime(session.endMs)}
                          </dd>
                          <dt class="font-medium text-muted-foreground">
                            Duration
                          </dt>
                          <dd class="font-mono">
                            {formatDuration(session.endMs - session.startMs)}
                          </dd>
                          <dt class="font-medium text-muted-foreground">
                            Category
                          </dt>
                          <dd>{session.category}</dd>
                          <dt class="font-medium text-muted-foreground">
                            Title
                          </dt>
                          <dd class="break-words">
                            {session.title || "(no title)"}
                          </dd>
                        </dl>
                      </div>
                    {/if}
                  </div>
                </div>
              {/each}
            </div>
          </div>
        {/if}
      </Card.Content>
    </Card.Root>
  </div>
</main>