import { invoke } from "@tauri-apps/api/core";
import { get, writable } from "svelte/store";
import {
    CalendarDate,
    getLocalTimeZone,
    today,
    type DateValue,
} from "@internationalized/date";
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

/**
 * Mirrors the Rust `TimelineSession` (camelCase over IPC): one recorded
 * session clipped to the queried window `[startMs, endMs)`. Idle rows are
 * included (styled apart client-side); `category` is the joined category
 * name with an "Uncategorized" fallback.
 */
export type TimelineSession = {
    id: number;
    startMs: number;
    endMs: number;
    appName: string;
    title: string;
    isIdle: boolean;
    category: string;
};

/**
 * Mirrors the Rust `DailyTotal` (camelCase over IPC): one calendar day's
 * recorded total. `dayStartMs` is the local midnight the day begins at
 * (the same value the query was asked about); `totalMs` counts all
 * recorded time, idle rows included, matching the dashboard's "today
 * total". Days without activity arrive as `totalMs === 0`.
 */
export type DailyTotal = {
    dayStartMs: number;
    totalMs: number;
};

export const CHART_COLORS = [
    "var(--chart-1)",
    "var(--chart-2)",
    "var(--chart-3)",
    "var(--chart-4)",
    "var(--chart-5)",
];

/**
 * Stable per-app chart color (roadmap item 31): the app name is hashed
 * (FNV-1a, 32-bit) onto the palette, so an app keeps the same color across
 * refreshes, range changes and rank shifts — color follows the entity, never
 * its position in the top list. The five slots mean two apps can share a
 * color; that is accepted (the palette is the design system's chart tokens,
 * and the legend/tooltip name every slice anyway). "Other" hashes as a name
 * like any other and therefore also keeps a fixed color.
 */
export function appColor(app: string): string {
    let hash = 2166136261; // FNV-1a 32-bit offset basis
    for (let i = 0; i < app.length; i++) {
        hash ^= app.charCodeAt(i);
        hash = Math.imul(hash, 16777619); // FNV-1a 32-bit prime
    }
    return CHART_COLORS[(hash >>> 0) % CHART_COLORS.length];
}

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

// Timeline (roadmap item 24) tracks the selected range, so it shares the
// sidebar's range picker but keeps its own stores and failure mode.
export const timelineSessions = writable<TimelineSession[]>([]);
export const timelineLoading = writable(true);
export const timelineError = writable("");

// Calendar (roadmap item 25): per-day totals for the month, keyed by the
// local midnight each day starts at. Like the dashboard it is fixed to
// "now" and keeps its own stores and failure mode.
export const dailyTotals = writable<Map<number, number>>(new Map());
export const calendarLoading = writable(true);
export const calendarError = writable("");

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

/**
 * The half-open window `[startMs, endMs)` of a selected range in epoch
 * milliseconds: local midnight of the start day up to the first millisecond
 * of the day *after* the end day, so no session time falls into a gap
 * between 23:59:59.999 and the next midnight. DST-correct via
 * {@link toStartOfDay}. Returns `null` when the range has no start day.
 */
export function rangeWindowMs(range: DateRange | undefined): {
    startMs: number;
    endMs: number;
    /** The local end day itself (not the exclusive boundary), for labels. */
    endDay: Date;
} | null {
    if (!range?.start) return null;

    const start = toStartOfDay(toLocalDate(range.start));
    const endDay = toLocalDate(range.end ?? range.start);
    const end = new Date(endDay.getFullYear(), endDay.getMonth(), endDay.getDate() + 1);

    return { startMs: start.getTime(), endMs: end.getTime(), endDay };
}

export type RangePreset = "day" | "week" | "month" | "year";

/**
 * The range of the `preset` unit containing `anchor` (roadmap item 26).
 * Weeks start on Monday, matching the calendar grid. Month and year ranges
 * span the whole calendar unit — December ends on the 31st and rolls into
 * the next year, February ends on the 28th or 29th depending on the year.
 * Everything is built from local calendar getters and `Date` constructor
 * arithmetic (which resolves day overflow and negatives), so the boundaries
 * are DST-correct and month/year rollovers work in both directions.
 */
export function presetRange(
    preset: RangePreset,
    anchor: Date
): { start: CalendarDate; end: CalendarDate } {
    const year = anchor.getFullYear();
    const month = anchor.getMonth();
    const day = anchor.getDate();

    if (preset === "day") {
        return {
            start: new CalendarDate(year, month + 1, day),
            end: new CalendarDate(year, month + 1, day),
        };
    }

    if (preset === "week") {
        // Monday-first: maps Sunday(0) six days back, Monday(1) to zero.
        // Negative and overflowing day numbers roll over via the constructor.
        const mondayOffset = (anchor.getDay() + 6) % 7;
        const monday = new Date(year, month, day - mondayOffset);
        const sunday = new Date(year, month, day - mondayOffset + 6);
        return {
            start: new CalendarDate(
                monday.getFullYear(),
                monday.getMonth() + 1,
                monday.getDate()
            ),
            end: new CalendarDate(
                sunday.getFullYear(),
                sunday.getMonth() + 1,
                sunday.getDate()
            ),
        };
    }

    if (preset === "month") {
        // Day 0 of the next month is the last day of this one.
        const daysInMonth = new Date(year, month + 1, 0).getDate();
        return {
            start: new CalendarDate(year, month + 1, 1),
            end: new CalendarDate(year, month + 1, daysInMonth),
        };
    }

    return {
        start: new CalendarDate(year, 1, 1),
        end: new CalendarDate(year, 12, 31),
    };
}

export async function refreshData(): Promise<void> {
    if (typeof window === "undefined") return;

    // Not named `window`: a local `const window` would shadow the global in
    // the `typeof window` guard above via the temporal dead zone.
    const bounds = rangeWindowMs(get(selectedRange));
    if (!bounds) return;

    rangeLabel.set(formatRangeLabel(new Date(bounds.startMs), bounds.endDay));
    isLoading.set(true);
    error.set("");

    try {
        const entries = await invoke<GroupedEntry[]>("get_grouped_data", {
            groupBy: "app_name",
            startTime: bounds.startMs,
            endTime: bounds.endMs,
        });

        const top = entries.slice(0, 7);
        const otherMs = entries.slice(7).reduce((sum, e) => sum + e.totalMs, 0);
        if (otherMs > 0) top.push({ name: "Other", totalMs: otherMs });

        const items = top.map((entry) => ({
            app: entry.name,
            duration: Math.round(entry.totalMs / 60000),
            color: appColor(entry.name),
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

/**
 * Loads the sessions behind the timeline page for the currently selected
 * range (roadmap item 24). Only the window goes to the backend — filters
 * (app, idle inclusion) are applied client-side over the loaded sessions.
 * The page re-calls this whenever {@link selectedRange} changes, so sidebar
 * range changes and the page's own day picker both reload it.
 */
// Guards against overlapping reloads: if the range changes twice quickly, a
// late response from the older request must not overwrite the newer one's
// sessions or clear its loading state.
let timelineRequestId = 0;

export async function refreshTimeline(): Promise<void> {
    if (typeof window === "undefined") return;

    // Not named `window`: same shadowing trap as in refreshData.
    const bounds = rangeWindowMs(get(selectedRange));
    if (!bounds) return;

    const requestId = ++timelineRequestId;
    timelineLoading.set(true);
    timelineError.set("");

    try {
        const sessions = await invoke<TimelineSession[]>("get_timeline_sessions", {
            startTime: bounds.startMs,
            endTime: bounds.endMs,
        });
        if (requestId !== timelineRequestId) return;
        timelineSessions.set(sessions);
    } catch (err) {
        if (requestId !== timelineRequestId) return;
        timelineError.set(String(err));
    } finally {
        if (requestId === timelineRequestId) timelineLoading.set(false);
    }
}

/**
 * The local day windows of the month containing `anchor` (roadmap item
 * 25): the local midnight of every day of the month plus the exclusive
 * end of the last one (the first midnight of the next month). Built from
 * local calendar getters, so it is DST-correct — on a spring-forward day
 * consecutive entries of `dayStarts` differ by 23 h, on a fall-back day
 * by 25 h. The backend never derives calendar days itself; it only clips
 * sessions to the windows handed to it.
 */
export function monthWindowMs(anchor: Date): {
    startMs: number;
    endMs: number;
    dayStarts: number[];
} {
    const year = anchor.getFullYear();
    const month = anchor.getMonth();
    const daysInMonth = new Date(year, month + 1, 0).getDate();

    const dayStarts: number[] = [];
    for (let day = 1; day <= daysInMonth; day++) {
        dayStarts.push(new Date(year, month, day).getTime());
    }

    return {
        startMs: dayStarts[0],
        // Day 0 of the next month: month overflow (December → January) is
        // handled by the Date constructor itself.
        endMs: new Date(year, month + 1, 1).getTime(),
        dayStarts,
    };
}

// Same stale-response guard as the timeline: two quick reloads (e.g. the
// month rolls over between two refreshes) must not let the older response
// overwrite the newer one's totals.
let calendarRequestId = 0;

/**
 * Loads the per-day totals behind the dashboard's calendar card for the
 * month containing `now` (roadmap item 25). The card re-calls this on
 * mount and on its refresh timer; a failure keeps the previous totals
 * rendered (anti-flicker, same policy as the timeline).
 */
export async function refreshCalendar(now: Date = new Date()): Promise<void> {
    if (typeof window === "undefined") return;

    const { dayStarts, endMs } = monthWindowMs(now);

    const requestId = ++calendarRequestId;
    calendarLoading.set(true);
    calendarError.set("");

    try {
        const totals = await invoke<DailyTotal[]>("get_daily_totals", {
            dayStarts,
            endMs,
        });
        if (requestId !== calendarRequestId) return;
        dailyTotals.set(new Map(totals.map((day) => [day.dayStartMs, day.totalMs])));
    } catch (err) {
        if (requestId !== calendarRequestId) return;
        calendarError.set(String(err));
    } finally {
        if (requestId === calendarRequestId) calendarLoading.set(false);
    }
}

/**
 * Mirrors the Rust `TrendSession` (camelCase over IPC): one tracked
 * session that *starts* inside the queried window, whole and never
 * clipped. The backend query is timezone-free; every bucketing below runs
 * on this machine's clock (see DECISIONS.md for why).
 */
export type TrendSession = {
    appName: string;
    title: string;
    startMs: number;
    durationMs: number;
};

/**
 * One aggregation cell: `index` is the hour (0–23) or the day of week
 * (Monday 0 … Sunday 6, Monday first).
 */
export type TrendBucket = { index: number; totalMs: number };

// Trends (roadmap item 27) is fixed to the trailing 30 calendar days and
// keeps its own stores and failure mode, like the dashboard and calendar.
export const trendsSessions = writable<TrendSession[]>([]);
export const trendsLoading = writable(true);
export const trendsError = writable("");

/**
 * The trends window: 30 calendar days ending today, half-open — local
 * midnight 29 days ago up to tomorrow's midnight. Midnight-aligned so the
 * window only changes when the day does (no flicker between refreshes),
 * DST-correct via the Date constructor, and computed from `now` so tests
 * can pin it.
 */
export function trendsWindowMs(now: Date): { startMs: number; endMs: number } {
    const year = now.getFullYear();
    const month = now.getMonth();
    const day = now.getDate();

    return {
        startMs: new Date(year, month, day - 29).getTime(),
        endMs: new Date(year, month, day + 1).getTime(),
    };
}

/**
 * Hours-of-day totals (roadmap item 27). Bucketed with `Date#getHours` on
 * the machine's clock, so a DST day simply has a 23 h or 25 h distribution
 * — no timezone table needed (see DECISIONS.md).
 */
export function bucketByHour(sessions: TrendSession[]): TrendBucket[] {
    const buckets: TrendBucket[] = Array.from({ length: 24 }, (_, index) => ({
        index,
        totalMs: 0,
    }));

    for (const session of sessions) {
        buckets[new Date(session.startMs).getHours()].totalMs += session.durationMs;
    }

    return buckets;
}

/**
 * Days-of-week totals (roadmap item 27), indexed Monday 0 … Sunday 6 —
 * Monday first, matching the labels the trends page draws. `getDay()`
 * returns 0 for Sunday, which maps to index 6.
 */
export function bucketByDayOfWeek(sessions: TrendSession[]): TrendBucket[] {
    const buckets: TrendBucket[] = Array.from({ length: 7 }, (_, index) => ({
        index,
        totalMs: 0,
    }));

    for (const session of sessions) {
        const day = new Date(session.startMs).getDay();
        buckets[(day === 0 ? 7 : day) - 1].totalMs += session.durationMs;
    }

    return buckets;
}

/**
 * The `count` longest tracked sessions (roadmap item 27): sorted by
 * duration descending, ties by earlier start. `Array.prototype.sort` is
 * stable (ES2019), so sessions equal on both keys keep the input order —
 * the backend returns them ordered by `(start_time, id)`, which makes the
 * result deterministic.
 */
export function topFocusBlocks(sessions: TrendSession[], count = 5): TrendSession[] {
    return [...sessions]
        .sort((a, b) => b.durationMs - a.durationMs || a.startMs - b.startMs)
        .slice(0, count);
}

/**
 * App switches (roadmap item 27): adjacent pairs of tracked sessions whose
 * app differs. The first session never counts — there is nothing before it
 * to switch *from* — and sessions are the ones the backend returned,
 * already filtered to tracked and ordered by start.
 */
export function countAppSwitches(sessions: TrendSession[]): number {
    let switches = 0;
    for (let i = 1; i < sessions.length; i++) {
        if (sessions[i].appName !== sessions[i - 1].appName) switches++;
    }
    return switches;
}

// Same stale-response guard as the timeline and calendar: a late response
// from an older request must not overwrite the newer one's sessions.
let trendsRequestId = 0;

/**
 * Loads the tracked sessions behind the trends page (roadmap item 27) for
 * the trailing 30 calendar days. The page calls this on mount only — the
 * window is day-aligned, so there is nothing to auto-refresh on a timer.
 */
export async function refreshTrends(now: Date = new Date()): Promise<void> {
    if (typeof window === "undefined") return;

    const { startMs, endMs } = trendsWindowMs(now);

    const requestId = ++trendsRequestId;
    trendsLoading.set(true);
    trendsError.set("");

    try {
        const sessions = await invoke<TrendSession[]>("get_trends_sessions", {
            startTime: startMs,
            endTime: endMs,
        });
        if (requestId !== trendsRequestId) return;
        trendsSessions.set(sessions);
    } catch (err) {
        if (requestId !== trendsRequestId) return;
        trendsError.set(String(err));
    } finally {
        if (requestId === trendsRequestId) trendsLoading.set(false);
    }
}

/**
 * Mirrors the Rust `Category` (camelCase over IPC). The category detail
 * page resolves the route's name to an id and color with {@link get_categories}
 * (roadmap item 28) — the dashboard's category breakdown only carries
 * names, no ids.
 */
export type Category = {
    id: number;
    name: string;
    color: string;
    productivityLevel: string;
};

export const categories = writable<Category[]>([]);
export const categoriesLoading = writable(true);
export const categoriesError = writable("");

/**
 * Mirrors the Rust `CategorizationRule` (camelCase over IPC, roadmap
 * item 17): one app-matching rule with a priority (lowest first, ties by
 * id — the backend's list order), three substring patterns (app name,
 * process path, window title; at least one must be non-empty) and the
 * category id matches route to.
 */
export type CategorizationRule = {
    id: number;
    priority: number;
    appPattern: string;
    processPattern: string;
    titlePattern: string;
    categoryId: number;
};

export const categorizationRules = writable<CategorizationRule[]>([]);
export const categorizationRulesLoading = writable(true);
export const categorizationRulesError = writable("");

// Per-app and per-category detail pages (roadmap item 28) are fixed to
// the same trailing 30 calendar days window as trends and reuse its
// session shape; each page keeps its own stores and failure mode, like
// every other fixed-range view.
export const appDetailSessions = writable<TrendSession[]>([]);
export const appDetailLoading = writable(true);
export const appDetailError = writable("");

export const categoryDetailSessions = writable<TrendSession[]>([]);
export const categoryDetailLoading = writable(true);
export const categoryDetailError = writable("");

// Search across app names and window titles (roadmap item 29): the query
// lives in the URL (/search?q=...) so results are linkable and back /
// forward re-runs them; the results reuse the trends session shape and
// the same store-clearing discipline as the detail pages, and the
// backend caps the result set with a bound limit so a broad term cannot
// stream the whole table into the page.
export const searchResults = writable<TrendSession[]>([]);
export const searchLoading = writable(false);
export const searchError = writable("");

/** How many matching sessions one search shows at most (backend-bound). */
export const SEARCH_RESULT_LIMIT = 50;

/**
 * The local midnights the detail pages bucket by: 30 consecutive days
 * ending today, oldest first. Same Date-constructor arithmetic as
 * {@link trendsWindowMs}, so `dayStarts[0]` is exactly that function's
 * `startMs` and the day after the last entry is its `endMs` — DST-correct.
 */
export function dayStartsInWindow(now: Date): number[] {
    const year = now.getFullYear();
    const month = now.getMonth();
    const day = now.getDate();

    return Array.from({ length: 30 }, (_, index) =>
        new Date(year, month, day - 29 + index).getTime()
    );
}

/**
 * Per-day totals for the detail pages' day bars (roadmap item 28): keyed
 * by each entry of `dayStarts`, zero for days without activity. Sessions
 * always start inside the window their query used, so every key is one of
 * `dayStarts`; the `has` guard just keeps a stray session from inventing
 * a bucket if that ever changes.
 */
export function bucketByDay(
    sessions: TrendSession[],
    dayStarts: number[]
): Map<number, number> {
    const totals = new Map<number, number>(dayStarts.map((day) => [day, 0]));

    for (const session of sessions) {
        const key = toStartOfDay(new Date(session.startMs)).getTime();
        if (!totals.has(key)) continue;
        totals.set(key, (totals.get(key) ?? 0) + session.durationMs);
    }

    return totals;
}

/**
 * Top groups over a detail page's sessions (roadmap item 28): sums
 * durations per key and returns the `count` biggest, sorted by total
 * descending and ties by name ascending so the order is deterministic —
 * the backend's `(start_time, id)` ordering says nothing about totals.
 */
export function topGroups(
    sessions: TrendSession[],
    count: number,
    key: "appName" | "title"
): GroupedEntry[] {
    const totals = new Map<string, number>();

    for (const session of sessions) {
        const name = session[key];
        totals.set(name, (totals.get(name) ?? 0) + session.durationMs);
    }

    return [...totals.entries()]
        .map(([name, totalMs]) => ({ name, totalMs }))
        .sort(
            (a, b) =>
                b.totalMs - a.totalMs || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0)
        )
        .slice(0, count);
}

// Same stale-response guards as the rest of the service: a late response
// from an older request must not overwrite the newer one's data.
let appDetailRequestId = 0;
let categoryDetailRequestId = 0;
let categoriesRequestId = 0;
let categorizationRulesRequestId = 0;
let searchRequestId = 0;

export async function refreshCategories(): Promise<void> {
    if (typeof window === "undefined") return;

    const requestId = ++categoriesRequestId;
    categoriesLoading.set(true);
    categoriesError.set("");

    try {
        const all = await invoke<Category[]>("get_categories");
        if (requestId !== categoriesRequestId) return;
        categories.set(all);
    } catch (err) {
        if (requestId !== categoriesRequestId) return;
        categoriesError.set(String(err));
    } finally {
        if (requestId === categoriesRequestId) categoriesLoading.set(false);
    }
}

/**
 * Loads the categorization rules (roadmap item 49) in the backend's
 * matching order — lowest priority first, ties by id — into the rules
 * store, with the same stale-response guard as every other read.
 */
export async function refreshCategorizationRules(): Promise<void> {
    if (typeof window === "undefined") return;

    const requestId = ++categorizationRulesRequestId;
    categorizationRulesLoading.set(true);
    categorizationRulesError.set("");

    try {
        const all =
            await invoke<CategorizationRule[]>("get_categorization_rules");
        if (requestId !== categorizationRulesRequestId) return;
        categorizationRules.set(all);
    } catch (err) {
        if (requestId !== categorizationRulesRequestId) return;
        categorizationRulesError.set(String(err));
    } finally {
        if (requestId === categorizationRulesRequestId)
            categorizationRulesLoading.set(false);
    }
}

/**
 * Loads the tracked sessions behind one app's detail page (roadmap item
 * 28) for the trailing 30 calendar days. Like trends, the window is
 * day-aligned, so the page refreshes on mount only.
 */
export async function refreshAppDetail(
    appName: string,
    now: Date = new Date()
): Promise<void> {
    if (typeof window === "undefined") return;

    const { startMs, endMs } = trendsWindowMs(now);

    const requestId = ++appDetailRequestId;
    appDetailLoading.set(true);
    appDetailError.set("");
    // The store is module-level and survives route changes within the
    // document, so it can still hold the *previous* app's sessions. Drop
    // them now or the page renders another entity's data under this app's
    // header (and the error/loading gates, which wait for empty sessions,
    // never fire).
    appDetailSessions.set([]);

    try {
        const sessions = await invoke<TrendSession[]>("get_app_sessions", {
            appName,
            startTime: startMs,
            endTime: endMs,
        });
        if (requestId !== appDetailRequestId) return;
        appDetailSessions.set(sessions);
    } catch (err) {
        if (requestId !== appDetailRequestId) return;
        appDetailError.set(String(err));
    } finally {
        if (requestId === appDetailRequestId) appDetailLoading.set(false);
    }
}

/**
 * Loads the tracked sessions behind one category's detail page (roadmap
 * item 28) for the trailing 30 calendar days. Like trends, the page
 * refreshes on mount only.
 */
export async function refreshCategoryDetail(
    categoryId: number,
    now: Date = new Date()
): Promise<void> {
    if (typeof window === "undefined") return;

    const { startMs, endMs } = trendsWindowMs(now);

    const requestId = ++categoryDetailRequestId;
    categoryDetailLoading.set(true);
    categoryDetailError.set("");
    // Same reasoning as refreshAppDetail: drop the previous category's
    // sessions at request start so the page never renders another entity's
    // data under this one's header.
    categoryDetailSessions.set([]);

    try {
        const sessions = await invoke<TrendSession[]>("get_category_sessions", {
            categoryId,
            startTime: startMs,
            endTime: endMs,
        });
        if (requestId !== categoryDetailRequestId) return;
        categoryDetailSessions.set(sessions);
    } catch (err) {
        if (requestId !== categoryDetailRequestId) return;
        categoryDetailError.set(String(err));
    } finally {
        if (requestId === categoryDetailRequestId) categoryDetailLoading.set(false);
    }
}

/**
 * Runs a search across app names and window titles (roadmap item 29).
 * The term is matched literally and case-insensitively by the backend,
 * which searches tracked time only and returns the newest matching
 * sessions first, capped at `limit` (bound as a query parameter there).
 * An empty or whitespace-only term still goes through the backend's
 * short-circuit — there is no "match everything" search — though the
 * page skips the call entirely and shows its hint instead.
 */
export async function refreshSearch(
    term: string,
    limit: number = SEARCH_RESULT_LIMIT
): Promise<void> {
    if (typeof window === "undefined") return;

    const requestId = ++searchRequestId;
    searchLoading.set(true);
    searchError.set("");
    // Same reasoning as the detail pages: the store is module-level and
    // survives route changes within the document, so drop the previous
    // term's results now or the page renders another query's matches
    // under this one's header while the request is in flight.
    searchResults.set([]);

    try {
        const sessions = await invoke<TrendSession[]>("search_activity", {
            term,
            limit,
        });
        if (requestId !== searchRequestId) return;
        searchResults.set(sessions);
    } catch (err) {
        if (requestId !== searchRequestId) return;
        searchError.set(String(err));
    } finally {
        if (requestId === searchRequestId) searchLoading.set(false);
    }
}

/**
 * Mirrors the Rust `WeeklyReport` (camelCase over IPC): the week's totals
 * split into active and idle (`activeMs + idleMs == totalMs`), the previous
 * week's total for comparison, per-day totals (every requested day present,
 * zero for days without activity), and the tracked-time top apps and
 * categories — the same `GroupedEntry` shape the dashboard's lists use.
 */
export type WeeklyReport = {
    days: DailyTotal[];
    totalMs: number;
    activeMs: number;
    idleMs: number;
    prevTotalMs: number;
    topApps: GroupedEntry[];
    topCategories: GroupedEntry[];
};

// Weekly report (roadmap item 30): one Monday-first calendar week,
// navigable backwards and forwards, with its own stores and failure mode
// like every other fixed-window view. The week being viewed is page state
// (never a module-level store), so refreshes take the anchor date.
export const weeklyReport = writable<WeeklyReport | null>(null);
export const weeklyLoading = writable(true);
export const weeklyError = writable("");

/**
 * The Monday-first local week containing `anchor` (roadmap item 30): the
 * local midnight of each of the seven days plus the exclusive end of the
 * last one (the next Monday's midnight). `getDay()` returns 0 for Sunday,
 * so `(getDay() + 6) % 7` maps Monday→0 … Sunday→6. DST-correct via the
 * Date constructor: consecutive entries of `dayStarts` differ by 23 h or
 * 25 h on DST days, and month/year overflow is handled by the constructor
 * itself — the week around 2026-01-01 starts on 2025-12-29, for instance.
 */
export function weekWindowMs(anchor: Date): { dayStarts: number[]; endMs: number } {
    const year = anchor.getFullYear();
    const month = anchor.getMonth();
    const day = anchor.getDate();

    const mondayOffset = (anchor.getDay() + 6) % 7;
    const dayStarts: number[] = [];
    for (let offset = 0; offset < 7; offset++) {
        dayStarts.push(new Date(year, month, day - mondayOffset + offset).getTime());
    }

    return {
        dayStarts,
        // Day 7 from Monday is always the next Monday — the constructor
        // handles month (and year) overflow.
        endMs: new Date(year, month, day - mondayOffset + 7).getTime(),
    };
}

// Same stale-response guard as the rest of the service: the week can change
// twice quickly (two clicks on the prev/next buttons), and a late response
// from the older request must not overwrite the newer week's report.
let weeklyRequestId = 0;

/**
 * Loads the report behind the weekly page (roadmap item 30) for the
 * Monday-first week containing `now`. Navigation shifts the anchor by whole
 * weeks and re-calls this; like the detail pages it clears the previous
 * week's report at request start, so the page never renders another week's
 * data under this week's header while the request is in flight.
 */
export async function refreshWeeklyReport(now: Date = new Date()): Promise<void> {
    if (typeof window === "undefined") return;

    const { dayStarts, endMs } = weekWindowMs(now);

    const requestId = ++weeklyRequestId;
    weeklyLoading.set(true);
    weeklyError.set("");
    weeklyReport.set(null);

    try {
        const report = await invoke<WeeklyReport>("get_weekly_report", {
            dayStarts,
            endMs,
        });
        if (requestId !== weeklyRequestId) return;
        weeklyReport.set(report);
    } catch (err) {
        if (requestId !== weeklyRequestId) return;
        weeklyError.set(String(err));
    } finally {
        if (requestId === weeklyRequestId) weeklyLoading.set(false);
    }
}

// ---------------------------------------------------------------------------
// Roadmap item 36: the current activity behind the focus page's
// distracting-app warning.
// ---------------------------------------------------------------------------

/** Mirrors the Rust `CurrentActivity` (camelCase over IPC). */
export type CurrentActivity = {
    appName: string;
    isIdle: boolean;
    categoryName: string | null;
    productivityLevel: string | null;
};

export const currentActivity = writable<CurrentActivity | null>(null);
export const currentActivityError = writable("");

/**
 * Loads the newest collector-recorded activity and its category's
 * productivity level. `null` means nothing has been recorded yet — an
 * empty table, not a failure. The focus page polls this every 5 s while
 * a run is active, with no stale-response guard: a slow invoke can be
 * overtaken by a later poll, leaving the older response to hold a stale
 * snapshot until the next poll lands — one poll interval of staleness at
 * most, the bounded design recorded in DECISIONS.md.
 */
export async function refreshCurrentActivity(): Promise<void> {
    if (typeof window === "undefined") return;

    try {
        const activity = await invoke<CurrentActivity | null>(
            "get_current_activity"
        );
        currentActivity.set(activity);
        currentActivityError.set("");
    } catch (err) {
        currentActivityError.set(String(err));
    }
}

// ---------------------------------------------------------------------------
// Roadmap item 49: the write side of custom app groups. The management
// page owns the status messages; these wrappers only cross IPC and let
// backend validation errors (duplicate or reserved name, unknown
// productivity level, missing category, all patterns blank) propagate as
// rejections carrying the backend's message — the same friendly strings
// the temp-DB tests pin.
// ---------------------------------------------------------------------------

/** Creates a category; resolves with the row the backend stored. */
export async function createCategory(
    name: string,
    color: string,
    productivityLevel: string
): Promise<Category> {
    return invoke<Category>("create_category", {
        name,
        color,
        productivityLevel,
    });
}

/** Renames a category and changes its colour and productivity level. */
export async function updateCategory(
    id: number,
    name: string,
    color: string,
    productivityLevel: string
): Promise<void> {
    await invoke("update_category", {
        id,
        name,
        color,
        productivityLevel,
    });
}

/**
 * Deletes a category. The backend drops the rules that routed to it and
 * unlinks the activity rows (they stay recorded, just uncategorised), so
 * callers refresh both stores after a success.
 */
export async function deleteCategory(id: number): Promise<void> {
    await invoke("delete_category", { id });
}

/** The fields a rule create/update carries (Tauri maps them to snake_case). */
export type CategorizationRuleInput = {
    priority: number;
    appPattern: string;
    processPattern: string;
    titlePattern: string;
    categoryId: number;
};

/** Creates a rule; resolves with the row the backend stored. */
export async function createCategorizationRule(
    rule: CategorizationRuleInput
): Promise<CategorizationRule> {
    return invoke<CategorizationRule>("create_categorization_rule", {
        ...rule,
    });
}

/** Updates a rule in place. */
export async function updateCategorizationRule(
    id: number,
    rule: CategorizationRuleInput
): Promise<void> {
    await invoke("update_categorization_rule", { id, ...rule });
}

/** Deletes a rule. Entries keep the category it already gave them. */
export async function deleteCategorizationRule(id: number): Promise<void> {
    await invoke("delete_categorization_rule", { id });
}

/**
 * Re-applies every rule to all existing activity rows and resolves with
 * the number of rows whose category changed (roadmap item 17's backfill,
 * surfaced in the UI). Idempotent.
 */
export async function backfillCategorization(): Promise<number> {
    return invoke<number>("backfill_categorization");
}
