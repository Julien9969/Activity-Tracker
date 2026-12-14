<script lang="ts">
  import { onMount } from "svelte";
  import { Badge } from "$lib/components/ui/badge";
  import * as Card from "$lib/components/ui/card";
  import {
    bucketByDayOfWeek,
    bucketByHour,
    countAppSwitches,
    refreshTrends,
    topFocusBlocks,
    trendsError,
    trendsLoading,
    trendsSessions,
    trendsWindowMs,
  } from "$lib/services/activityDataService";

  // Roadmap item 27: the backend returns the whole tracked sessions of the
  // trailing 30 days (timezone-free query); every trend below is bucketed
  // client-side on this machine's clock, so DST needs no special case and
  // no timezone table ever leaves the app (see DECISIONS.md).

  /** Monday-first weekday labels; bucket index 0 is Monday, 6 is Sunday. */
  const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

  const hours = $derived(bucketByHour($trendsSessions));
  const days = $derived(bucketByDayOfWeek($trendsSessions));
  const blocks = $derived(topFocusBlocks($trendsSessions, 5));
  const switches = $derived(countAppSwitches($trendsSessions));
  const trackedMs = $derived(
    $trendsSessions.reduce((sum, session) => sum + session.durationMs, 0)
  );

  const maxHourMs = $derived(Math.max(0, ...hours.map((b) => b.totalMs)));
  const maxDayMs = $derived(Math.max(0, ...days.map((b) => b.totalMs)));

  // Set in onMount, never during prerender (adapter-static): the window
  // label would otherwise be baked into the generated HTML with the
  // build date.
  let windowLabel = $state("");

  // The bar whose tooltip is showing; hover and keyboard focus both set
  // it, blur/mouseleave clear it (same pattern as CalendarCard).
  let activeHour = $state<number | null>(null);
  let activeDay = $state<number | null>(null);

  onMount(async () => {
    const now = new Date();
    const { startMs, endMs } = trendsWindowMs(now);
    const opts = { month: "short", day: "numeric" } as const;
    const start = new Date(startMs).toLocaleDateString(undefined, opts);
    // endMs is exclusive: the last day of the window is today.
    const end = new Date(endMs - 1).toLocaleDateString(undefined, {
      ...opts,
      year: "numeric",
    });
    windowLabel = start === end ? end : `${start} – ${end}`;

    await refreshTrends(now);
  });

  /**
   * Minute-precision duration, same formatter and same reasoning as
   * DashboardStats: trend tiles have no use for seconds.
   */
  function formatDuration(ms: number): string {
    const totalMinutes = Math.max(0, Math.round(ms / 60_000));
    const hours = Math.floor(totalMinutes / 60);
    const minutes = totalMinutes % 60;
    if (hours > 0) {
      return minutes === 0 ? `${hours}h` : `${hours}h ${minutes}m`;
    }
    return `${minutes}m`;
  }

  function formatStart(ms: number): string {
    return new Date(ms).toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  }

  function hourLabel(index: number): string {
    return `${String(index).padStart(2, "0")}:00`;
  }

  /**
   * Bar height as a percentage of the tallest bucket, with a visible
   * sliver for tiny buckets next to a huge one. Single series, one hue
   * (primary): magnitude is encoded by length alone.
   */
  function barPercent(totalMs: number, maxMs: number): number {
    if (totalMs <= 0 || maxMs <= 0) return 0;
    return Math.max(2, Math.round((totalMs / maxMs) * 100));
  }
</script>

<main class="flex-1 bg-background">
  <div class="mx-auto flex w-full max-w-6xl flex-col gap-6 px-6 py-6">
    <header class="space-y-1">
      <h1 class="text-2xl font-semibold tracking-tight">Trends</h1>
      <p class="text-sm text-muted-foreground">
        How the last 30 days of tracked time spread across hours, weekdays
        and focus blocks.
        {#if windowLabel}
          <span class="font-medium text-foreground">{windowLabel}</span>
        {/if}
      </p>
    </header>

    {#if $trendsLoading && $trendsSessions.length === 0}
      <p class="py-12 text-center text-sm text-muted-foreground">
        Loading trends…
      </p>
    {:else if $trendsError && $trendsSessions.length === 0}
      <p class="py-12 text-center text-sm text-destructive">
        {$trendsError}
      </p>
    {:else if $trendsSessions.length === 0}
      <p class="py-12 text-center text-sm text-muted-foreground">
        No activity recorded in the last 30 days.
      </p>
    {:else}
      <div class="grid gap-6 md:grid-cols-2">
        <Card.Root class="md:col-span-2">
          <Card.Header>
            <Card.Title>Hours of the day</Card.Title>
            <Card.Description>
              Whole sessions attributed to the hour they started in.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <div class="flex h-36 items-end gap-0.5">
              {#each hours as bucket (bucket.index)}
                <button
                  type="button"
                  class="relative flex h-full flex-1 flex-col justify-end rounded-sm hover:bg-accent/50 focus-visible:bg-accent/50"
                  data-hour={bucket.index}
                  aria-label={`${hourLabel(bucket.index)}: ${
                    bucket.totalMs > 0
                      ? `${formatDuration(bucket.totalMs)} recorded`
                      : "no time recorded"
                  }`}
                  onmouseenter={() => (activeHour = bucket.index)}
                  onmouseleave={() => {
                    if (activeHour === bucket.index) activeHour = null;
                  }}
                  onfocus={() => (activeHour = bucket.index)}
                  onblur={() => {
                    if (activeHour === bucket.index) activeHour = null;
                  }}
                >
                  {#if bucket.totalMs > 0}
                    <div
                      class="w-full rounded-t-[4px] bg-primary"
                      style="height: {barPercent(
                        bucket.totalMs,
                        maxHourMs
                      )}%"
                    ></div>
                  {:else}
                    <div
                      class="h-0.5 w-full rounded-full bg-border"
                      aria-hidden="true"
                    ></div>
                  {/if}
                  {#if activeHour === bucket.index}
                    <span
                      role="tooltip"
                      class="pointer-events-none absolute -top-8 left-1/2 z-10 -translate-x-1/2 whitespace-nowrap rounded bg-foreground px-2 py-1 text-xs text-background"
                    >
                      {hourLabel(bucket.index)} — {bucket.totalMs > 0
                        ? formatDuration(bucket.totalMs)
                        : "no time"}
                    </span>
                  {/if}
                </button>
              {/each}
            </div>
            <div
              class="mt-1 flex gap-0.5 text-xs text-muted-foreground"
              aria-hidden="true"
            >
              {#each hours as bucket (bucket.index)}
                <span class="flex-1 text-center tabular-nums">
                  {bucket.index % 6 === 0 ? bucket.index : ""}
                </span>
              {/each}
            </div>
          </Card.Content>
        </Card.Root>

        <Card.Root>
          <Card.Header>
            <Card.Title>Days of the week</Card.Title>
            <Card.Description>
              Tracked time per weekday, Monday first.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <div class="flex h-36 items-end gap-0.5">
              {#each days as bucket (bucket.index)}
                <button
                  type="button"
                  class="relative flex h-full flex-1 flex-col justify-end rounded-sm hover:bg-accent/50 focus-visible:bg-accent/50"
                  data-day={WEEKDAYS[bucket.index]}
                  aria-label={`${WEEKDAYS[bucket.index]}: ${
                    bucket.totalMs > 0
                      ? `${formatDuration(bucket.totalMs)} recorded`
                      : "no time recorded"
                  }`}
                  onmouseenter={() => (activeDay = bucket.index)}
                  onmouseleave={() => {
                    if (activeDay === bucket.index) activeDay = null;
                  }}
                  onfocus={() => (activeDay = bucket.index)}
                  onblur={() => {
                    if (activeDay === bucket.index) activeDay = null;
                  }}
                >
                  {#if bucket.totalMs > 0}
                    <div
                      class="w-full rounded-t-[4px] bg-primary"
                      style="height: {barPercent(
                        bucket.totalMs,
                        maxDayMs
                      )}%"
                    ></div>
                  {:else}
                    <div
                      class="h-0.5 w-full rounded-full bg-border"
                      aria-hidden="true"
                    ></div>
                  {/if}
                  {#if activeDay === bucket.index}
                    <span
                      role="tooltip"
                      class="pointer-events-none absolute -top-8 left-1/2 z-10 -translate-x-1/2 whitespace-nowrap rounded bg-foreground px-2 py-1 text-xs text-background"
                    >
                      {WEEKDAYS[bucket.index]} — {bucket.totalMs > 0
                        ? formatDuration(bucket.totalMs)
                        : "no time"}
                    </span>
                  {/if}
                </button>
              {/each}
            </div>
            <div
              class="mt-1 flex gap-0.5 text-xs text-muted-foreground"
              aria-hidden="true"
            >
              {#each WEEKDAYS as weekday}
                <span class="flex-1 text-center">{weekday}</span>
              {/each}
            </div>
          </Card.Content>
        </Card.Root>

        <Card.Root>
          <Card.Header>
            <Card.Title>Switching</Card.Title>
            <Card.Description>
              Adjacent tracked sessions on a different app.
            </Card.Description>
          </Card.Header>
          <Card.Content class="grid grid-cols-2 gap-3">
            <div class="rounded-md border p-3">
              <p class="text-xs text-muted-foreground">App switches</p>
              <p
                class="text-2xl font-semibold tabular-nums"
                data-app-switches={switches}
              >
                {switches}
              </p>
              <p class="text-xs text-muted-foreground">
                across {$trendsSessions.length} tracked session{$trendsSessions.length === 1
                  ? ""
                  : "s"}
              </p>
            </div>
            <div class="rounded-md border p-3">
              <p class="text-xs text-muted-foreground">Tracked time</p>
              <p class="text-2xl font-semibold tabular-nums">
                {formatDuration(trackedMs)}
              </p>
              <p class="text-xs text-muted-foreground">
                in the last 30 days
              </p>
            </div>
          </Card.Content>
        </Card.Root>

        <Card.Root class="md:col-span-2">
          <Card.Header>
            <Card.Title>Longest focus blocks</Card.Title>
            <Card.Description>
              The five longest tracked sessions in the window.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <ol class="space-y-2">
              {#each blocks as block, i (i)}
                <li
                  class="flex items-center justify-between gap-3 rounded-md border p-3"
                  data-focus-app={block.appName}
                >
                  <div class="flex min-w-0 items-center gap-3">
                    <span
                      class="w-6 shrink-0 text-center font-mono text-sm text-muted-foreground"
                    >
                      {i + 1}
                    </span>
                    <div class="min-w-0">
                      <p class="truncate text-sm font-semibold">
                        {block.appName}
                      </p>
                      <p class="truncate text-xs text-muted-foreground">
                        {block.title || "(no title)"} · started
                        {formatStart(block.startMs)}
                      </p>
                    </div>
                  </div>
                  <Badge
                    variant="secondary"
                    class="min-w-18 justify-center font-mono text-xs"
                  >
                    {formatDuration(block.durationMs)}
                  </Badge>
                </li>
              {/each}
            </ol>
          </Card.Content>
        </Card.Root>
      </div>
    {/if}
  </div>
</main>