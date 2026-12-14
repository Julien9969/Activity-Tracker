<script lang="ts">
  import { page } from "$app/state";
  import { Badge } from "$lib/components/ui/badge";
  import * as Card from "$lib/components/ui/card";
  import {
    bucketByDay,
    categories,
    categoriesError,
    categoriesLoading,
    categoryDetailError,
    categoryDetailLoading,
    categoryDetailSessions,
    dayStartsInWindow,
    refreshCategories,
    refreshCategoryDetail,
    topGroups,
    trendsWindowMs,
  } from "$lib/services/activityDataService";

  // Roadmap item 28: the per-category detail page. Categories are routed
  // by name (the dashboard's breakdown only carries names, no ids), so
  // the page first resolves the name against `get_categories`, then loads
  // the category's sessions with the same trailing-30-days contract as
  // the trends page. "Uncategorized" is a virtual bucket with no id and
  // never resolves here — the dashboard does not link to it either.

  /** SvelteKit percent-decodes route params, so this is the real name. */
  const categoryName = $derived(page.params.name);

  const category = $derived(
    $categories.find((candidate) => candidate.name === categoryName)
  );

  const sessions = $derived($categoryDetailSessions);
  const totalMs = $derived(sessions.reduce((sum, s) => sum + s.durationMs, 0));
  const topApps = $derived(topGroups(sessions, 5, "appName"));

  // Set by the first effect below, never at module init: the window label
  // would otherwise be baked into the generated HTML with the build date.
  let dayStarts = $state<number[]>([]);
  let windowLabel = $state("");

  const dayTotals = $derived(bucketByDay(sessions, dayStarts));
  const activeDays = $derived(
    [...dayTotals.values()].filter((ms) => ms > 0).length
  );
  const maxDayMs = $derived(Math.max(0, ...dayTotals.values()));

  // The day whose tooltip is showing; hover and keyboard focus both set
  // it, blur/mouseleave clear it (same pattern as the trends page).
  let activeDay = $state<number | null>(null);

  // Runs client-side after mount and re-runs when the route param changes
  // (back/forward between two categories reuses this component instance).
  $effect(() => {
    const name = categoryName;
    if (!name) return;

    const now = new Date();
    dayStarts = dayStartsInWindow(now);
    const { startMs, endMs } = trendsWindowMs(now);
    const opts = { month: "short", day: "numeric" } as const;
    const start = new Date(startMs).toLocaleDateString(undefined, opts);
    // endMs is exclusive: the last day of the window is today.
    const end = new Date(endMs - 1).toLocaleDateString(undefined, {
      ...opts,
      year: "numeric",
    });
    windowLabel = start === end ? end : `${start} – ${end}`;

    void refreshCategories();
  });

  // Second effect: once the category list has arrived, resolve the name
  // to an id and load its sessions. Re-runs whenever the resolved
  // category changes; does nothing while the list is missing or the name
  // does not resolve (the not-found gate below covers that state).
  $effect(() => {
    const match = category;
    if (!match) return;
    void refreshCategoryDetail(match.id);
  });

  /**
   * Minute-precision duration, same formatter and same reasoning as the
   * trends page: detail tiles have no use for seconds.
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

  function dayLabel(dayStartMs: number): string {
    return new Date(dayStartMs).toLocaleDateString(undefined, {
      month: "short",
      day: "numeric",
    });
  }

  /**
   * Bar height as a percentage of the tallest day, with a visible sliver
   * for tiny days next to huge ones. Single series, one hue (primary):
   * magnitude is encoded by length alone — the category colour only
   * decorates the header.
   */
  function barPercent(totalMs: number, maxMs: number): number {
    if (totalMs <= 0 || maxMs <= 0) return 0;
    return Math.max(2, Math.round((totalMs / maxMs) * 100));
  }
</script>

<main class="flex-1 bg-background">
  <div class="mx-auto flex w-full max-w-6xl flex-col gap-6 px-6 py-6">
    <header class="space-y-1">
      <h1
        class="flex items-center gap-2 text-2xl font-semibold tracking-tight"
        data-category-name={categoryName}
      >
        {#if category}
          <span
            class="size-3 shrink-0 rounded-full"
            style="background-color: {category.color}"
            aria-hidden="true"
          ></span>
        {/if}
        {categoryName}
      </h1>
      <p class="text-sm text-muted-foreground">
        Tracked time per day for this category over the last 30 days.
        {#if windowLabel}
          <span class="font-medium text-foreground">{windowLabel}</span>
        {/if}
      </p>
    </header>

    {#if $categoriesLoading && category === undefined}
      <p class="py-12 text-center text-sm text-muted-foreground">
        Loading…
      </p>
    {:else if $categoriesError && category === undefined}
      <p class="py-12 text-center text-sm text-destructive">
        {$categoriesError}
      </p>
    {:else if category === undefined}
      <p class="py-12 text-center text-sm text-muted-foreground">
        No category named “{categoryName}”.
      </p>
    {:else if $categoryDetailLoading && sessions.length === 0}
      <p class="py-12 text-center text-sm text-muted-foreground">
        Loading…
      </p>
    {:else if $categoryDetailError && sessions.length === 0}
      <p class="py-12 text-center text-sm text-destructive">
        {$categoryDetailError}
      </p>
    {:else if sessions.length === 0}
      <p class="py-12 text-center text-sm text-muted-foreground">
        No tracked activity for this category in the last 30 days.
      </p>
    {:else}
      <div class="grid gap-6 md:grid-cols-3">
        <div class="rounded-md border p-4">
          <p class="text-xs text-muted-foreground">Tracked time</p>
          <p
            class="text-2xl font-semibold tabular-nums"
            data-total-ms={totalMs}
          >
            {formatDuration(totalMs)}
          </p>
          <p class="text-xs text-muted-foreground">in the last 30 days</p>
        </div>
        <div class="rounded-md border p-4">
          <p class="text-xs text-muted-foreground">Sessions</p>
          <p
            class="text-2xl font-semibold tabular-nums"
            data-session-count={sessions.length}
          >
            {sessions.length}
          </p>
          <p class="text-xs text-muted-foreground">whole tracked sessions</p>
        </div>
        <div class="rounded-md border p-4">
          <p class="text-xs text-muted-foreground">Active days</p>
          <p
            class="text-2xl font-semibold tabular-nums"
            data-active-days={activeDays}
          >
            {activeDays}
          </p>
          <p class="text-xs text-muted-foreground">of the last 30 days</p>
        </div>
      </div>

      <Card.Root>
        <Card.Header>
          <Card.Title>Time per day</Card.Title>
          <Card.Description>
            Whole sessions attributed to the day they started in.
          </Card.Description>
        </Card.Header>
        <Card.Content>
          <div class="flex h-36 items-end gap-0.5">
            {#each dayStarts as dayStart (dayStart)}
              {@const totalMs = dayTotals.get(dayStart) ?? 0}
              <button
                type="button"
                class="relative flex h-full flex-1 flex-col justify-end rounded-sm hover:bg-accent/50 focus-visible:bg-accent/50"
                data-day-start={dayStart}
                aria-label={`${dayLabel(dayStart)}: ${
                  totalMs > 0
                    ? `${formatDuration(totalMs)} recorded`
                    : "no time recorded"
                }`}
                onmouseenter={() => (activeDay = dayStart)}
                onmouseleave={() => {
                  if (activeDay === dayStart) activeDay = null;
                }}
                onfocus={() => (activeDay = dayStart)}
                onblur={() => {
                  if (activeDay === dayStart) activeDay = null;
                }}
              >
                {#if totalMs > 0}
                  <div
                    class="w-full rounded-t-[4px] bg-primary"
                    style="height: {barPercent(totalMs, maxDayMs)}%"
                  ></div>
                {:else}
                  <div
                    class="h-0.5 w-full rounded-full bg-border"
                    aria-hidden="true"
                  ></div>
                {/if}
                {#if activeDay === dayStart}
                  <span
                    role="tooltip"
                    class="pointer-events-none absolute -top-8 left-1/2 z-10 -translate-x-1/2 whitespace-nowrap rounded bg-foreground px-2 py-1 text-xs text-background"
                  >
                    {dayLabel(dayStart)} — {totalMs > 0
                      ? formatDuration(totalMs)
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
            {#each dayStarts as dayStart, i (dayStart)}
              <span class="flex-1 text-center tabular-nums">
                {i % 5 === 0 ? new Date(dayStart).getDate() : ""}
              </span>
            {/each}
          </div>
        </Card.Content>
      </Card.Root>

      <Card.Root>
        <Card.Header>
          <Card.Title>Top apps</Card.Title>
          <Card.Description>
            The five apps with the most tracked time in this category.
          </Card.Description>
        </Card.Header>
        <Card.Content>
          <ul class="space-y-2">
            {#each topApps as entry, i (entry.name)}
              <li
                class="flex items-center justify-between gap-3 rounded-md border p-3"
                data-top-app={entry.name}
              >
                <div class="flex min-w-0 items-center gap-3">
                  <span
                    class="w-6 shrink-0 text-center font-mono text-sm text-muted-foreground"
                  >
                    {i + 1}
                  </span>
                  <a
                    class="truncate text-sm font-semibold hover:underline"
                    href="/apps/{encodeURIComponent(entry.name)}"
                  >
                    {entry.name}
                  </a>
                </div>
                <Badge
                  variant="secondary"
                  class="min-w-18 justify-center font-mono text-xs"
                >
                  {formatDuration(entry.totalMs)}
                </Badge>
              </li>
            {/each}
          </ul>
        </Card.Content>
      </Card.Root>
    {/if}
  </div>
</main>