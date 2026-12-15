<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { save } from "@tauri-apps/plugin-dialog";
  import ChevronLeftIcon from "@lucide/svelte/icons/chevron-left";
  import ChevronRightIcon from "@lucide/svelte/icons/chevron-right";
  import { onMount } from "svelte";
  import { Button } from "$lib/components/ui/button";
  import * as Card from "$lib/components/ui/card";
  import {
    refreshWeeklyReport,
    weekWindowMs,
    weeklyError,
    weeklyLoading,
    weeklyReport,
  } from "$lib/services/activityDataService";

  // Roadmap item 30: the weekly view of the dashboard's numbers. The week
  // is Monday-first and page state — navigation shifts the anchor by whole
  // weeks and re-queries; the service clears the previous week's report at
  // request start, so the page never renders another week's numbers. The
  // backend receives client-computed local midnights and never derives
  // calendar days itself (see DECISIONS.md).

  /** How many entries each top list shows; the backend returns every group. */
  const TOP_N = 5;

  /** Monday-first weekday labels; day index 0 is Monday, 6 is Sunday. */
  const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

  const report = $derived($weeklyReport);
  const topApps = $derived((report?.topApps ?? []).slice(0, TOP_N));
  const topCategories = $derived(
    (report?.topCategories ?? []).slice(0, TOP_N)
  );
  const deltaMs = $derived(report ? report.totalMs - report.prevTotalMs : 0);
  const maxDayMs = $derived(
    Math.max(0, ...(report?.days ?? []).map((day) => day.totalMs))
  );

  // Set in onMount (and after each navigation), never during prerender
  // (adapter-static): the window label would otherwise be baked into the
  // generated HTML with the build date.
  let weekAnchor = $state(new Date());
  let weekLabel = $state("");

  // The day bar whose tooltip is showing; hover and keyboard focus both
  // set it, blur/mouseleave clear it (same pattern as the trends page).
  let activeDay = $state<number | null>(null);

  /**
   * Minute-precision duration, same formatter and same reasoning as
   * DashboardStats: weekly tiles have no use for seconds.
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

  function formatDelta(deltaMs: number): string {
    const sign = deltaMs >= 0 ? "+" : "-";
    return `${sign}${formatDuration(Math.abs(deltaMs))}`;
  }

  /**
   * Bar height as a percentage of the tallest day, with a visible sliver
   * for a tiny day next to a huge one. Single series, one hue (primary):
   * magnitude is encoded by length alone (same rule as the trends page).
   */
  function barPercent(totalMs: number, maxMs: number): number {
    if (totalMs <= 0 || maxMs <= 0) return 0;
    return Math.max(2, Math.round((totalMs / maxMs) * 100));
  }

  function computeLabel(dayStarts: number[], endMs: number): string {
    const opts = { month: "short", day: "numeric" } as const;
    const start = new Date(dayStarts[0]).toLocaleDateString(undefined, opts);
    // endMs is exclusive: the last day of the week is Sunday.
    const end = new Date(endMs - 1).toLocaleDateString(undefined, {
      ...opts,
      year: "numeric",
    });
    return start === end ? end : `${start} – ${end}`;
  }

  async function loadWeek() {
    const { dayStarts, endMs } = weekWindowMs(weekAnchor);
    weekLabel = computeLabel(dayStarts, endMs);
    await refreshWeeklyReport(weekAnchor);
  }

  function shiftWeek(offset: number) {
    // Whole weeks only: the Date constructor handles month and year
    // overflow, so the shifted anchor lands on the same weekday.
    weekAnchor = new Date(
      weekAnchor.getFullYear(),
      weekAnchor.getMonth(),
      weekAnchor.getDate() + offset * 7
    );
    void loadWeek();
  }

  onMount(() => {
    void loadWeek();
  });

  // Export flow (roadmap item 30): the same shape as the settings export —
  // the native save dialog picks the file, then the backend re-queries the
  // week and writes it. The window sent is the *viewed* week's (the anchor
  // at click time), so exporting after navigating exports what is on
  // screen. The returned count is the number of days the file covers.
  let exportStatus = $state<{ ok: boolean; text: string } | null>(null);
  let exporting = $state<"csv" | "json" | null>(null);

  async function exportWeek(kind: "csv" | "json") {
    if (exporting !== null) return;
    exporting = kind;
    exportStatus = null;
    try {
      const { dayStarts, endMs } = weekWindowMs(weekAnchor);
      const start = new Date(dayStarts[0]);
      const stamp = `${start.getFullYear()}-${String(start.getMonth() + 1).padStart(2, "0")}-${String(start.getDate()).padStart(2, "0")}`;
      const filePath = await save({
        defaultPath: `weekly-report-${stamp}.${kind}`,
        filters: [{ name: kind.toUpperCase(), extensions: [kind] }],
      });
      if (filePath === null) return; // user cancelled the dialog
      const count = await invoke<number>(
        kind === "csv"
          ? "export_weekly_report_csv"
          : "export_weekly_report_json",
        { path: filePath, dayStarts, endMs },
      );
      exportStatus = {
        ok: true,
        text: `Exported ${count} ${count === 1 ? "day" : "days"} to ${filePath}.`,
      };
    } catch (error) {
      exportStatus = { ok: false, text: `Export failed: ${String(error)}` };
    } finally {
      exporting = null;
    }
  }
</script>

<main class="flex-1 bg-background">
  <div class="mx-auto flex w-full max-w-6xl flex-col gap-6 px-6 py-6">
    <header class="flex items-start justify-between gap-4">
      <div class="space-y-1">
        <h1 class="text-2xl font-semibold tracking-tight">Weekly report</h1>
        <p class="text-sm text-muted-foreground">
          A Monday-first week of the dashboard's numbers, with the previous
          week for comparison.
          {#if weekLabel}
            <span class="font-medium text-foreground" data-week-label>
              {weekLabel}
            </span>
          {/if}
        </p>
      </div>
      <div class="flex shrink-0 items-center gap-2 pt-1">
        <Button
          variant="outline"
          size="icon"
          aria-label="Previous week"
          onclick={() => shiftWeek(-1)}
        >
          <ChevronLeftIcon />
        </Button>
        <Button
          variant="outline"
          size="icon"
          aria-label="Next week"
          onclick={() => shiftWeek(1)}
        >
          <ChevronRightIcon />
        </Button>
      </div>
    </header>

    {#if $weeklyLoading && report === null}
      <p class="py-12 text-center text-sm text-muted-foreground">
        Loading week…
      </p>
    {:else if $weeklyError && report === null}
      <p class="py-12 text-center text-sm text-destructive">
        {$weeklyError}
      </p>
    {:else if !report || report.totalMs === 0}
      <p class="py-12 text-center text-sm text-muted-foreground">
        No activity recorded this week.
      </p>
    {:else}
      <div class="grid gap-6 md:grid-cols-2">
        <Card.Root class="md:col-span-2">
          <Card.Header>
            <Card.Title>This week</Card.Title>
            <Card.Description>
              All recorded time, split into active and idle.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <div class="grid grid-cols-3 gap-3">
              <div class="rounded-md border p-3">
                <p class="text-xs text-muted-foreground">Total</p>
                <p
                  class="text-2xl font-semibold tabular-nums"
                  data-week-total={report.totalMs}
                >
                  {formatDuration(report.totalMs)}
                </p>
                <p class="text-xs text-muted-foreground">
                  {#if report.prevTotalMs > 0}
                    {formatDelta(deltaMs)} vs previous week
                  {:else}
                    no activity in the previous week
                  {/if}
                </p>
              </div>
              <div class="rounded-md border p-3">
                <p class="text-xs text-muted-foreground">Active</p>
                <p
                  class="text-2xl font-semibold tabular-nums"
                  data-week-active={report.activeMs}
                >
                  {formatDuration(report.activeMs)}
                </p>
              </div>
              <div class="rounded-md border p-3">
                <p class="text-xs text-muted-foreground">Idle</p>
                <p
                  class="text-2xl font-semibold tabular-nums"
                  data-week-idle={report.idleMs}
                >
                  {formatDuration(report.idleMs)}
                </p>
              </div>
            </div>
          </Card.Content>
        </Card.Root>

        <Card.Root class="md:col-span-2">
          <Card.Header>
            <Card.Title>Days of the week</Card.Title>
            <Card.Description>
              Recorded time per day, Monday first.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <div class="flex h-36 items-end gap-0.5">
              {#each report.days as day, i (day.dayStartMs)}
                <button
                  type="button"
                  class="relative flex h-full flex-1 flex-col justify-end rounded-sm hover:bg-accent/50 focus-visible:bg-accent/50"
                  data-day={day.dayStartMs}
                  aria-label={`${WEEKDAYS[i]}: ${
                    day.totalMs > 0
                      ? `${formatDuration(day.totalMs)} recorded`
                      : "no time recorded"
                  }`}
                  onmouseenter={() => (activeDay = i)}
                  onmouseleave={() => {
                    if (activeDay === i) activeDay = null;
                  }}
                  onfocus={() => (activeDay = i)}
                  onblur={() => {
                    if (activeDay === i) activeDay = null;
                  }}
                >
                  {#if day.totalMs > 0}
                    <div
                      class="w-full rounded-t-[4px] bg-primary"
                      style="height: {barPercent(day.totalMs, maxDayMs)}%"
                    ></div>
                  {:else}
                    <div
                      class="h-0.5 w-full rounded-full bg-border"
                      aria-hidden="true"
                    ></div>
                  {/if}
                  {#if activeDay === i}
                    <span
                      role="tooltip"
                      class="pointer-events-none absolute -top-8 left-1/2 z-10 -translate-x-1/2 whitespace-nowrap rounded bg-foreground px-2 py-1 text-xs text-background"
                    >
                      {WEEKDAYS[i]} — {day.totalMs > 0
                        ? formatDuration(day.totalMs)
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
            <Card.Title>Top apps</Card.Title>
            <Card.Description>
              Tracked time per app this week.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <ul class="space-y-1">
              {#each topApps as app (app.name)}
                <li class="flex items-center justify-between gap-2 text-sm">
                  <a
                    class="truncate hover:underline"
                    href="/apps/{encodeURIComponent(app.name)}"
                    data-top-app-link={app.name}
                  >
                    {app.name}
                  </a>
                  <span class="font-mono tabular-nums text-muted-foreground">
                    {formatDuration(app.totalMs)}
                  </span>
                </li>
              {/each}
            </ul>
          </Card.Content>
        </Card.Root>

        <Card.Root>
          <Card.Header>
            <Card.Title>Top categories</Card.Title>
            <Card.Description>
              Tracked time per category this week.
            </Card.Description>
          </Card.Header>
          <Card.Content>
            <ul class="space-y-1">
              {#each topCategories as category (category.name)}
                <li class="flex items-center justify-between gap-2 text-sm">
                  {#if category.name === "Uncategorized"}
                    <!-- The virtual bucket has no category id, so it has no
                    detail page — plain text, not a link (same rule as the
                    dashboard). -->
                    <span class="truncate">{category.name}</span>
                  {:else}
                    <a
                      class="truncate hover:underline"
                      href="/categories/{encodeURIComponent(category.name)}"
                      data-top-category-link={category.name}
                    >
                      {category.name}
                    </a>
                  {/if}
                  <span class="font-mono tabular-nums text-muted-foreground">
                    {formatDuration(category.totalMs)}
                  </span>
                </li>
              {/each}
            </ul>
          </Card.Content>
        </Card.Root>

        <Card.Root class="md:col-span-2">
          <Card.Header>
            <Card.Title>Export</Card.Title>
            <Card.Description>
              Writes this week's totals, per-day totals and top lists to a
              file.
            </Card.Description>
          </Card.Header>
          <Card.Content class="space-y-3">
            <div class="flex gap-2">
              <Button
                variant="outline"
                class="flex-1"
                disabled={exporting !== null}
                onclick={() => exportWeek("csv")}
              >
                Export CSV
              </Button>
              <Button
                variant="outline"
                class="flex-1"
                disabled={exporting !== null}
                onclick={() => exportWeek("json")}
              >
                Export JSON
              </Button>
            </div>
            {#if exportStatus}
              <p
                class={exportStatus.ok
                  ? "text-sm text-green-600"
                  : "text-sm text-destructive"}
                role="status"
              >
                {exportStatus.text}
              </p>
            {/if}
          </Card.Content>
        </Card.Root>
      </div>
    {/if}
  </div>
</main>