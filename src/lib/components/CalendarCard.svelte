<script lang="ts">
    import { onDestroy, onMount } from "svelte";
    import * as Card from "$lib/components/ui/card/index.js";
    import {
        calendarError,
        calendarLoading,
        dailyTotals,
        monthWindowMs,
        refreshCalendar,
    } from "$lib/services/activityDataService";

    /** Monday-first weekday headers; the grid pads the first row to match. */
    const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

    /**
     * Minute-precision duration, same formatter and same reasoning as
     * DashboardStats: a calendar cell has no use for seconds.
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

    type DayCell = { day: number; startMs: number };

    // Set in onMount, never during prerender (adapter-static): the month
    // label and the day grid would otherwise be baked into the HTML with
    // the build date.
    let monthLabel = $state("");
    let cells = $state<(DayCell | null)[]>([]);
    let hasAnyTime = $state(false);

    // The day whose tooltip is showing, keyed by dayStartMs. Hover and
    // keyboard focus both set it; blur/mouseleave clear it.
    let activeDay = $state<number | null>(null);

    let calendarTimer: number | null = null;
    // onMount awaits the first query, so a navigation during that await must
    // not leave the refresh timer running after this component is gone.
    let destroyed = false;

    /** Rebuilds the cell list and the "any time this month" flag from the stores. */
    function rebuildCells(): void {
        hasAnyTime = cells.some((cell) => cell !== null && ($dailyTotals.get(cell.startMs) ?? 0) > 0);
    }

    // Tracks which month the grid was built for, so the 60 s timer only
    // rebuilds it when the month actually changed.
    let renderedMonthKey = "";

    /**
     * Rebuilds the month label and day grid for `now`. When the page is
     * left open across a month boundary (an always-on tracker machine over
     * New Year's Eve), the grid must follow the new month: otherwise the
     * totals map holds the new month's midnights while the grid still keys
     * on the old month's, and the card silently reads as empty.
     */
    function syncMonth(now: Date): void {
        const key = `${now.getFullYear()}-${now.getMonth()}`;
        if (key === renderedMonthKey) return;
        renderedMonthKey = key;

        monthLabel = now.toLocaleDateString(undefined, {
            month: "long",
            year: "numeric",
        });

        const { dayStarts } = monthWindowMs(now);
        // Leading blanks: Monday-first grid, Sunday is getDay() === 0.
        const leadingBlanks = (new Date(dayStarts[0]).getDay() + 6) % 7;
        cells = [
            ...Array<null>(leadingBlanks).fill(null),
            ...dayStarts.map((startMs, index): DayCell => ({ day: index + 1, startMs })),
        ];
        // Any hovered day belonged to the old month's grid.
        activeDay = null;
    }

    onMount(async () => {
        const now = new Date();
        syncMonth(now);

        await refreshCalendar(now);
        if (destroyed) return;
        rebuildCells();

        // Grid and query window are always computed from the same instant,
        // so a month rollover can never desynchronise them.
        calendarTimer = window.setInterval(() => {
            const tickNow = new Date();
            syncMonth(tickNow);
            void refreshCalendar(tickNow);
        }, 60 * 1000);
    });

    // The totals map is replaced wholesale on every refresh, so the "any
    // time" flag has to be recomputed whenever it changes.
    $effect(() => {
        // Touch the store so the effect re-runs on refresh.
        void $dailyTotals;
        if (cells.length > 0) rebuildCells();
    });

    onDestroy(() => {
        destroyed = true;
        if (calendarTimer !== null) clearInterval(calendarTimer);
    });

    function totalFor(cell: DayCell): number {
        return $dailyTotals.get(cell.startMs) ?? 0;
    }

    function tooltipText(cell: DayCell): string {
        const total = totalFor(cell);
        return total > 0 ? `${formatDuration(total)} recorded` : "No time recorded";
    }
</script>

<Card.Root class="w-80">
    <Card.Header>
        <Card.Title>Calendar</Card.Title>
        <Card.Description>
            Total time per day{monthLabel ? ` — ${monthLabel}` : ""}
        </Card.Description>
    </Card.Header>
    <Card.Content>
        {#if $calendarLoading && $dailyTotals.size === 0}
            <p class="text-sm text-muted-foreground">Loading…</p>
        {:else if $calendarError && $dailyTotals.size === 0}
            <p class="text-sm text-destructive">{$calendarError}</p>
        {:else if !hasAnyTime}
            <p class="text-sm text-muted-foreground">No activity recorded this month.</p>
        {:else}
            <div class="grid grid-cols-7 gap-1 text-center">
                {#each WEEKDAYS as weekday}
                    <span class="text-xs text-muted-foreground">{weekday}</span>
                {/each}
                {#each cells as cell, i (i)}
                    {#if cell}
                        <button
                            type="button"
                            class="relative flex h-9 flex-col items-center justify-center rounded-md border text-sm tabular-nums hover:bg-accent focus-visible:bg-accent"
                            data-day-start-ms={cell.startMs}
                            aria-label="{monthLabel} {cell.day}: {tooltipText(cell)}"
                            onmouseenter={() => (activeDay = cell.startMs)}
                            onmouseleave={() => {
                                if (activeDay === cell.startMs) activeDay = null;
                            }}
                            onfocus={() => (activeDay = cell.startMs)}
                            onblur={() => {
                                if (activeDay === cell.startMs) activeDay = null;
                            }}
                        >
                            {cell.day}
                            {#if totalFor(cell) > 0}
                                <span
                                    class="absolute bottom-1 h-1 w-1 rounded-full bg-primary"
                                    aria-hidden="true"></span>
                            {/if}
                            {#if activeDay === cell.startMs}
                                <span
                                    role="tooltip"
                                    class="pointer-events-none absolute -top-8 left-1/2 z-10 -translate-x-1/2 whitespace-nowrap rounded bg-foreground px-2 py-1 text-xs text-background"
                                >
                                    {tooltipText(cell)}
                                </span>
                            {/if}
                        </button>
                    {:else}
                        <span aria-hidden="true"></span>
                    {/if}
                {/each}
            </div>
        {/if}
    </Card.Content>
</Card.Root>