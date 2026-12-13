import { invoke } from "@tauri-apps/api/core";
import { get, writable } from "svelte/store";
import { getLocalTimeZone, today, type DateValue } from "@internationalized/date";
import type { DateRange } from "bits-ui";

export type GroupedEntry = { name: string; totalMs: number };
export type ChartItem = { app: string; duration: number; color: string };

/**
 * Mirrors the Rust `DashboardSummary` (camelCase over IPC). `totalMs` is
 * all recorded time (`activeMs + idleMs == totalMs`); `prevTotalMs` is the
 * total of the previous period of the same length; the top lists use the
 * tracked-time predicate of `get_grouped_data`, so they match the chart.
 */
export type DashboardSummary = {
    totalMs: number;
    activeMs: number;
    idleMs: number;
    prevTotalMs: number;
    topApps: GroupedEntry[];
    topCategories: GroupedEntry[];
};

// TODO should assign per apps (maybe generate using app name hash)
const CHART_COLORS = [
    "var(--chart-1)",
    "var(--chart-2)",
    "var(--chart-3)",
    "var(--chart-4)",
    "var(--chart-5)",
];

const localTimeZone = getLocalTimeZone();
const todayLocal = today(localTimeZone);

export const selectedRange = writable<DateRange>({
    start: todayLocal,
    end: todayLocal,
});

export const chartData = writable<ChartItem[]>([]);
export const totalMinutes = writable(0);
export const isLoading = writable(true);
export const error = writable("");
export const rangeLabel = writable("");

// Dashboard (roadmap item 23) keeps its own stores: the donut range and the
// dashboard's fixed "today" range fail and load independently.
export const dashboard = writable<DashboardSummary | null>(null);
export const dashboardLoading = writable(true);
export const dashboardError = writable("");

/**
 * First millisecond of `date`'s local day. Built from local calendar getters,
 * so it is DST-correct: consecutive days differ by 23h on spring-forward
 * days and 25h on fall-back days (local time zones only — pass the result
 * straight to the backend as epoch ms).
 */
export function toStartOfDay(date: Date): Date {
    return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

/**
 * Last millisecond (23:59:59.999) of `date`'s local day. DST-correct like
 * {@link toStartOfDay}. Used for inclusive day comparisons; queries pass the
 * exclusive next-day start instead (the backend window is half-open).
 */
export function toEndOfDay(date: Date): Date {
    return new Date(date.getFullYear(), date.getMonth(), date.getDate(), 23, 59, 59, 999);
}

function toLocalDate(value: DateValue): Date {
    return value.toDate(localTimeZone);
}

function formatRangeLabel(start: Date, end: Date): string {
    const labelStart = start.toLocaleDateString(undefined, {
        month: "long",
        day: "numeric",
        year: "numeric",
    });

    const labelEnd = end.toLocaleDateString(undefined, {
        month: "long",
        day: "numeric",
        year: "numeric",
    });

    return labelStart === labelEnd ? labelStart : `${labelStart} - ${labelEnd}`;
}

function rangesEqual(a: DateRange, b: DateRange): boolean {
    if (!a.start || !b.start) return false;

    const aStart = toStartOfDay(toLocalDate(a.start)).getTime();
    const aEnd = toEndOfDay(toLocalDate(a.end ?? a.start)).getTime();
    const bStart = toStartOfDay(toLocalDate(b.start)).getTime();
    const bEnd = toEndOfDay(toLocalDate(b.end ?? b.start)).getTime();

    return aStart === bStart && aEnd === bEnd;
}

export function setRange(range: DateRange | undefined): void {
    if (!range?.start) return;

    const current = get(selectedRange);
    if (rangesEqual(current, range)) return;

    selectedRange.set(range);
    void refreshData();
}

export async function refreshData(): Promise<void> {
    if (typeof window === "undefined") return;

    const range = get(selectedRange);
    if (!range?.start) return;

    const start = toStartOfDay(toLocalDate(range.start));
    const endDay = toLocalDate(range.end ?? range.start);
    // The backend window is half-open [start, end): pass the first
    // millisecond of the day *after* the end day, so no session time falls
    // into a gap between 23:59:59.999 and the next midnight.
    const end = new Date(endDay.getFullYear(), endDay.getMonth(), endDay.getDate() + 1);

    rangeLabel.set(formatRangeLabel(start, endDay));
    isLoading.set(true);
    error.set("");

    try {
        const entries = await invoke<GroupedEntry[]>("get_grouped_data", {
            groupBy: "app_name",
            startTime: start.getTime(),
            endTime: end.getTime(),
        });

        const top = entries.slice(0, 7);
        const otherMs = entries.slice(7).reduce((sum, e) => sum + e.totalMs, 0);
        if (otherMs > 0) top.push({ name: "Other", totalMs: otherMs });

        const items = top.map((entry, index) => ({
            app: entry.name,
            duration: Math.round(entry.totalMs / 60000),
            color: CHART_COLORS[index % CHART_COLORS.length],
        }));

        chartData.set(items);
        totalMinutes.set(items.reduce((acc, item) => acc + item.duration, 0));
    } catch (err) {
        error.set(String(err));
    } finally {
        isLoading.set(false);
    }
}

let refreshTimer: number | null = null;

export function startAutoRefresh(intervalMs = 60 * 1000): () => void {
    if (typeof window === "undefined") return stopAutoRefresh;

    stopAutoRefresh();
    refreshTimer = window.setInterval(() => {
        void refreshData();
    }, intervalMs);

    return stopAutoRefresh;
}

export function stopAutoRefresh(): void {
    if (refreshTimer === null) return;

    clearInterval(refreshTimer);
    refreshTimer = null;
}

/**
 * The dashboard's fixed "today" window: local midnight up to `now`
 * (roadmap item 23). DST-correct via {@link toStartOfDay}; at exactly
 * midnight the window is empty, which the backend answers with zeros. The
 * previous period of the same length is derived by the backend from this
 * window, so the frontend only ever sends the current one.
 */
export function todayRange(now: Date): { startMs: number; endMs: number } {
    return { startMs: toStartOfDay(now).getTime(), endMs: now.getTime() };
}

export async function refreshDashboard(now: Date = new Date()): Promise<void> {
    if (typeof window === "undefined") return;

    const { startMs, endMs } = todayRange(now);
    dashboardLoading.set(true);
    dashboardError.set("");

    try {
        const summary = await invoke<DashboardSummary>("get_dashboard_summary", {
            startTime: startMs,
            endTime: endMs,
        });
        dashboard.set(summary);
    } catch (err) {
        dashboardError.set(String(err));
    } finally {
        dashboardLoading.set(false);
    }
}

let dashboardRefreshTimer: number | null = null;

/**
 * Periodic dashboard refresh, owned by the dashboard component (the donut
 * has its own timer via {@link startAutoRefresh} — the two ranges and
 * failure modes are independent).
 */
export function startDashboardAutoRefresh(intervalMs = 60 * 1000): () => void {
    if (typeof window === "undefined") return stopDashboardAutoRefresh;

    stopDashboardAutoRefresh();
    dashboardRefreshTimer = window.setInterval(() => {
        void refreshDashboard();
    }, intervalMs);

    return stopDashboardAutoRefresh;
}

export function stopDashboardAutoRefresh(): void {
    if (dashboardRefreshTimer === null) return;

    clearInterval(dashboardRefreshTimer);
    dashboardRefreshTimer = null;
}
