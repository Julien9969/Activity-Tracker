<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import * as Card from "$lib/components/ui/card/index.js";
  import {
    dashboard,
    dashboardError,
    dashboardLoading,
    refreshDashboard,
    startDashboardAutoRefresh,
    stopDashboardAutoRefresh,
  } from "$lib/services/activityDataService";

  // The dashboard shows the five biggest entries per list; the backend
  // returns everything, sliced here like the donut's top-7.
  const TOP_N = 5;

  /**
   * Minute-precision duration for the stat tiles: "3h 30m", "45m", "0m".
   * Deliberately simpler than the away-time prompt's formatter — a daily
   * dashboard has no use for seconds.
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

  // Set in onMount, never during prerender: the app is built with
  // adapter-static, so a module-level or init-time date would be baked
  // into the generated HTML with the build date.
  let todayLabel = $state("");

  const topApps = $derived(($dashboard?.topApps ?? []).slice(0, TOP_N));
  const topCategories = $derived(($dashboard?.topCategories ?? []).slice(0, TOP_N));
  const deltaMs = $derived($dashboard ? $dashboard.totalMs - $dashboard.prevTotalMs : 0);

  let stopRefresh: (() => void) | null = null;
  // onMount awaits the first query, so a navigation during that await must
  // not leave the module-level refresh timer running after this component
  // is gone.
  let destroyed = false;

  onMount(async () => {
    todayLabel = new Date().toLocaleDateString(undefined, {
      weekday: "long",
      month: "long",
      day: "numeric",
    });
    await refreshDashboard();
    if (destroyed) {
      stopDashboardAutoRefresh();
      return;
    }
    stopRefresh = startDashboardAutoRefresh(60 * 1000);
  });

  onDestroy(() => {
    destroyed = true;
    stopRefresh?.();
  });
</script>

<Card.Root>
  <Card.Header>
    <Card.Title>Today</Card.Title>
    <Card.Description>{todayLabel}</Card.Description>
  </Card.Header>
  <Card.Content class="space-y-4">
    {#if $dashboardLoading && $dashboard === null}
      <p class="text-sm text-muted-foreground">Loading…</p>
    {:else if $dashboardError && $dashboard === null}
      <p class="text-sm text-destructive">{$dashboardError}</p>
    {:else if !$dashboard || $dashboard.totalMs === 0}
      <p class="text-sm text-muted-foreground">No activity recorded today.</p>
    {:else}
      <div class="grid grid-cols-3 gap-3">
        <div class="rounded-md border p-3">
          <p class="text-xs text-muted-foreground">Total</p>
          <p class="text-2xl font-semibold tabular-nums">
            {formatDuration($dashboard.totalMs)}
          </p>
          <p class="text-xs text-muted-foreground">
            {#if $dashboard.prevTotalMs > 0}
              {formatDelta(deltaMs)} vs previous period
            {:else}
              no activity in the previous period
            {/if}
          </p>
        </div>
        <div class="rounded-md border p-3">
          <p class="text-xs text-muted-foreground">Active</p>
          <p class="text-2xl font-semibold tabular-nums">
            {formatDuration($dashboard.activeMs)}
          </p>
        </div>
        <div class="rounded-md border p-3">
          <p class="text-xs text-muted-foreground">Idle</p>
          <p class="text-2xl font-semibold tabular-nums">
            {formatDuration($dashboard.idleMs)}
          </p>
        </div>
      </div>

      <div class="grid grid-cols-2 gap-4">
        <div>
          <p class="text-sm font-medium">Top apps</p>
          <ul class="mt-2 space-y-1">
            {#each topApps as app (app.name)}
              <li class="flex items-center justify-between gap-2 text-sm">
                <!-- Roadmap item 28: every app name opens its detail page. -->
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
        </div>
        <div>
          <p class="text-sm font-medium">Top categories</p>
          <ul class="mt-2 space-y-1">
            {#each topCategories as category (category.name)}
              <li class="flex items-center justify-between gap-2 text-sm">
                {#if category.name === "Uncategorized"}
                  <!-- The virtual bucket has no category id, so it has no
                  detail page — plain text, not a link. -->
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
        </div>
      </div>
    {/if}
  </Card.Content>
</Card.Root>