import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { CalendarDate } from "@internationalized/date";
import type { DateRange } from "bits-ui";
import { get } from "svelte/store";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  appColor,
  appDetailError,
  appDetailLoading,
  appDetailSessions,
  backfillCategorization,
  bucketByDay,
  bucketByDayOfWeek,
  bucketByHour,
  calendarError,
  calendarLoading,
  categories,
  categoriesError,
  categoriesLoading,
  categorizationRules,
  categorizationRulesError,
  categorizationRulesLoading,
  categoryDetailError,
  categoryDetailLoading,
  categoryDetailSessions,
  CHART_COLORS,
  chartData,
  countAppSwitches,
  createCategorizationRule,
  createCategory,
  currentActivity,
  currentActivityError,
  dailyTotals,
  dashboard,
  dashboardError,
  dashboardLoading,
  dayStartsInWindow,
  deleteCategorizationRule,
  deleteCategory,
  error,
  isLoading,
  monthWindowMs,
  presetRange,
  rangeWindowMs,
  refreshAppDetail,
  refreshCalendar,
  refreshCategories,
  refreshCategoryDetail,
  refreshCategorizationRules,
  refreshCurrentActivity,
  refreshDashboard,
  refreshData,
  refreshSearch,
  refreshTimeline,
  refreshTrends,
  refreshWeeklyReport,
  SEARCH_RESULT_LIMIT,
  searchError,
  searchLoading,
  searchResults,
  selectedRange,
  timelineError,
  timelineLoading,
  timelineSessions,
  todayRange,
  toEndOfDay,
  toStartOfDay,
  topFocusBlocks,
  topGroups,
  totalMinutes,
  trendsError,
  trendsLoading,
  trendsSessions,
  trendsWindowMs,
  updateCategorizationRule,
  updateCategory,
  weeklyError,
  weeklyLoading,
  weeklyReport,
  weekWindowMs,
  type Category,
  type CurrentActivity,
  type DashboardSummary,
  type DailyTotal,
  type TrendSession,
  type WeeklyReport,
} from "./activityDataService";

type GroupedDataArgs = { groupBy: string; startTime: number; endTime: number };
type DashboardArgs = { startTime: number; endTime: number };
type TimelineArgs = { startTime: number; endTime: number };
type DailyTotalsArgs = { dayStarts: number[]; endMs: number };
type TrendsArgs = { startTime: number; endTime: number };
type AppDetailArgs = { appName: string; startTime: number; endTime: number };
type CategoryDetailArgs = {
  categoryId: number;
  startTime: number;
  endTime: number;
};
type SearchArgs = { term: string; limit: number };
type WeeklyArgs = { dayStarts: number[]; endMs: number };

function trend(
  appName: string,
  startMs: number,
  durationMs: number,
  title = ""
): TrendSession {
  return { appName, title, startMs, durationMs };
}

function selectDay(year: number, month: number, day: number) {
  const day1 = new CalendarDate(year, month, day);
  selectedRange.set({ start: day1, end: day1 });
}

// A reference copy of the FNV-1a assignment appColor uses, so the tests pin
// the algorithm itself: any divergent hash (FNV-1 instead of FNV-1a, a wrong
// basis or prime, a dropped `>>> 0`, a wrong modulo base) fails against it.
// Because a copy can drift along with the implementation, the determinism
// test below also anchors one value to a first-principles ground truth.
function expectedColor(app: string): string {
  let hash = 2166136261;
  for (let i = 0; i < app.length; i++) {
    hash ^= app.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return CHART_COLORS[(hash >>> 0) % CHART_COLORS.length];
}

function weekly(totalMs: number): WeeklyReport {
  return {
    days: [{ dayStartMs: new Date(2026, 0, 12).getTime(), totalMs }],
    totalMs,
    activeMs: totalMs,
    idleMs: 0,
    prevTotalMs: 0,
    topApps: [],
    topCategories: [],
  };
}

beforeEach(() => {
  chartData.set([]);
  totalMinutes.set(0);
  error.set("");
  isLoading.set(true);
  dashboard.set(null);
  dashboardError.set("");
  dashboardLoading.set(true);
  timelineSessions.set([]);
  timelineError.set("");
  timelineLoading.set(true);
  dailyTotals.set(new Map());
  calendarError.set("");
  calendarLoading.set(true);
  trendsSessions.set([]);
  trendsError.set("");
  trendsLoading.set(true);
  categories.set([]);
  categoriesError.set("");
  categoriesLoading.set(true);
  appDetailSessions.set([]);
  appDetailError.set("");
  appDetailLoading.set(true);
  categoryDetailSessions.set([]);
  categoryDetailError.set("");
  categoryDetailLoading.set(true);
  searchResults.set([]);
  searchError.set("");
  searchLoading.set(false);
  weeklyReport.set(null);
  weeklyError.set("");
  weeklyLoading.set(true);
  currentActivity.set(null);
  currentActivityError.set("");
  selectDay(2026, 1, 15);
});

afterEach(() => {
  clearMocks();
});

describe("refreshData", () => {
  it("queries grouped data for the selected local day and maps it to chart items", async () => {
    const calls: Array<{ cmd: string; args: GroupedDataArgs }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as GroupedDataArgs });
      return [
        { name: "Code", totalMs: 10 * 60_000 },
        { name: "Firefox", totalMs: 3 * 60_000 },
      ];
    });

    await refreshData();

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_grouped_data");
    const args = calls[0].args;
    expect(args.groupBy).toBe("app_name");
    // Bounds are local-day boundaries around 2026-01-15.
    const start = new Date(args.startTime);
    expect([start.getFullYear(), start.getMonth(), start.getDate()]).toEqual([2026, 0, 15]);
    expect([start.getHours(), start.getMinutes(), start.getSeconds()]).toEqual([0, 0, 0]);
    // endTime is the exclusive boundary: first ms of the next local day.
    const end = new Date(args.endTime);
    expect([end.getFullYear(), end.getMonth(), end.getDate()]).toEqual([2026, 0, 16]);
    expect([end.getHours(), end.getMinutes(), end.getSeconds()]).toEqual([0, 0, 0]);
    expect(args.endTime).toBeGreaterThan(args.startTime);

    // Colors follow the app name (roadmap item 31), not the list position:
    // the expected values come from the reference FNV-1a implementation.
    expect(get(chartData)).toEqual([
      { app: "Code", duration: 10, color: expectedColor("Code") },
      { app: "Firefox", duration: 3, color: expectedColor("Firefox") },
    ]);
    expect(get(totalMinutes)).toBe(13);
    expect(get(isLoading)).toBe(false);
    expect(get(error)).toBe("");
  });

  it("collapses everything beyond the top 7 into an Other slice", async () => {
    const entries = Array.from({ length: 9 }, (_, i) => ({
      name: `App${i}`,
      totalMs: (i + 1) * 60_000,
    }));
    mockIPC(() => entries);

    await refreshData();

    const items = get(chartData);
    expect(items).toHaveLength(8);
    expect(items.slice(0, 7).map((i) => i.app)).toEqual([
      "App0",
      "App1",
      "App2",
      "App3",
      "App4",
      "App5",
      "App6",
    ]);
    expect(items[7].app).toBe("Other");
    // App7 (8 min) + App8 (9 min).
    expect(items[7].duration).toBe(17);
    expect(get(totalMinutes)).toBe(1 + 2 + 3 + 4 + 5 + 6 + 7 + 17);
  });

  it("handles an empty result without errors", async () => {
    mockIPC(() => []);

    await refreshData();

    expect(get(chartData)).toEqual([]);
    expect(get(totalMinutes)).toBe(0);
    expect(get(isLoading)).toBe(false);
    expect(get(error)).toBe("");
  });

  it("surfaces backend failures in the error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshData();

    expect(get(error)).toContain("db exploded");
    expect(get(isLoading)).toBe(false);
  });
});

describe("appColor", () => {
  it("is deterministic and always lands on a palette color", () => {
    const names = ["Code", "Firefox", "Other", "Spotify", "Acme, Inc.", ""];
    for (const name of names) {
      expect(appColor(name)).toBe(expectedColor(name));
      expect(CHART_COLORS).toContain(appColor(name));
    }
    expect(appColor("Code")).toBe(appColor("Code"));
    // First-principles anchor, independent of the reference copy above: the
    // empty string processes no bytes, so its hash is the FNV-1a offset
    // basis, and 2166136261 % 5 = 1 → palette slot 1.
    expect(appColor("")).toBe("var(--chart-2)");
  });

  it("is not constant: distinct names spread across the palette", () => {
    const names = [
      "Code",
      "Firefox",
      "Chrome",
      "Svelte",
      "Docker",
      "Slack",
      "Telegram",
      "Vim",
      "Emacs",
      "Zoom",
    ];
    // The ten names hit every palette slot (verified by hand against the
    // FNV-1a values), so a collapsing hash — even a merely weakly spread
    // one — fails here.
    const distinct = new Set(names.map(appColor));
    expect(distinct.size).toBe(5);
  });

  it("assigns each app the same color regardless of rank order", async () => {
    mockIPC(() => [
      { name: "Code", totalMs: 30 * 60_000 },
      { name: "Firefox", totalMs: 20 * 60_000 },
      { name: "Spotify", totalMs: 10 * 60_000 },
    ]);
    await refreshData();
    const first = new Map(get(chartData).map((i) => [i.app, i.color]));

    // Same data, different rank order: the color must follow the app, not
    // the slot it happens to land in (the bug index-based assignment had).
    mockIPC(() => [
      { name: "Spotify", totalMs: 10 * 60_000 },
      { name: "Code", totalMs: 30 * 60_000 },
      { name: "Firefox", totalMs: 20 * 60_000 },
    ]);
    await refreshData();
    const second = new Map(get(chartData).map((i) => [i.app, i.color]));

    for (const app of ["Code", "Firefox", "Spotify"]) {
      expect(first.get(app)).toBe(expectedColor(app));
      expect(second.get(app)).toBe(first.get(app));
    }
  });
});

// The TZ is pinned to Europe/Paris in vitest.config.ts, so these assert real
// DST-correct day lengths rather than a fixed 24h.
describe("local day boundaries (DST)", () => {
  const HOUR = 3_600_000;

  it("ordinary days are 24h long", () => {
    const start = toStartOfDay(new Date(2026, 0, 15)).getTime();
    const next = toStartOfDay(new Date(2026, 0, 16)).getTime();
    expect(next - start).toBe(24 * HOUR);
  });

  it("fall-back day is 25h long (Europe/Paris 2025-10-26)", () => {
    const start = toStartOfDay(new Date(2025, 9, 26)).getTime();
    const next = toStartOfDay(new Date(2025, 9, 27)).getTime();
    expect(next - start).toBe(25 * HOUR);
    expect(toEndOfDay(new Date(2025, 9, 26)).getTime()).toBe(next - 1);
  });

  it("spring-forward day is 23h long (Europe/Paris 2025-03-30)", () => {
    const start = toStartOfDay(new Date(2025, 2, 30)).getTime();
    const next = toStartOfDay(new Date(2025, 2, 31)).getTime();
    expect(next - start).toBe(23 * HOUR);
    expect(toEndOfDay(new Date(2025, 2, 30)).getTime()).toBe(next - 1);
  });

  it("queries the fall-back day with its real 25h epoch span", async () => {
    const calls: Array<{ cmd: string; args: GroupedDataArgs }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as GroupedDataArgs });
      return [];
    });

    selectDay(2025, 10, 26);
    await refreshData();

    expect(calls).toHaveLength(1);
    // Exclusive end: the fall-back day query spans its full real 25 h.
    expect(calls[0].args.endTime - calls[0].args.startTime).toBe(25 * HOUR);
  });
});

// Roadmap item 23: the dashboard's fixed "today" window and refresh path.
describe("refreshDashboard", () => {
  const summary: DashboardSummary = {
    totalMs: (3 * 60 + 30) * 60_000,
    activeMs: 3 * 3600_000,
    idleMs: 30 * 60_000,
    prevTotalMs: 2 * 3600_000,
    topApps: [{ name: "Code", totalMs: 2 * 3600_000 }],
    topCategories: [{ name: "Work", totalMs: 2 * 3600_000 }],
  };

  it("queries the window from local midnight up to the given now", async () => {
    const calls: Array<{ cmd: string; args: DashboardArgs }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as DashboardArgs });
      return summary;
    });

    await refreshDashboard(new Date(2026, 0, 15, 14, 30));

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_dashboard_summary");
    const start = new Date(calls[0].args.startTime);
    expect([
      start.getFullYear(),
      start.getMonth(),
      start.getDate(),
      start.getHours(),
      start.getMinutes(),
      start.getSeconds(),
    ]).toEqual([2026, 0, 15, 0, 0, 0]);
    expect(calls[0].args.endTime).toBe(new Date(2026, 0, 15, 14, 30).getTime());

    expect(get(dashboard)).toEqual(summary);
    expect(get(dashboardLoading)).toBe(false);
    expect(get(dashboardError)).toBe("");
  });

  it("surfaces backend failures in the dashboard error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshDashboard(new Date(2026, 0, 15, 12, 0));

    expect(get(dashboardError)).toContain("db exploded");
    expect(get(dashboard)).toBeNull();
    expect(get(dashboardLoading)).toBe(false);
  });
});

describe("todayRange", () => {
  const HOUR = 3_600_000;

  it("spans local midnight to now on an ordinary day", () => {
    const { startMs, endMs } = todayRange(new Date(2026, 0, 15, 14, 30));
    const start = new Date(startMs);
    expect([start.getFullYear(), start.getMonth(), start.getDate()]).toEqual([
      2026,
      0,
      15,
    ]);
    expect([start.getHours(), start.getMinutes(), start.getSeconds()]).toEqual([
      0,
      0,
      0,
    ]);
    expect(endMs - startMs).toBe(14 * HOUR + 30 * 60_000);
  });

  it("anchors on the real DST-correct local midnight", () => {
    // Europe/Paris fall-back: local midnight Oct 26 -> Oct 27 is 25 h. The
    // clock strikes 02:00 twice, so local noon on Oct 26 is 13 h of real
    // time after local midnight even though the clock shows only 12 h.
    const { startMs, endMs } = todayRange(new Date(2025, 9, 26, 12, 0));
    expect(endMs - startMs).toBe(13 * HOUR);
    expect(toStartOfDay(new Date(2025, 9, 27)).getTime() - startMs).toBe(
      25 * HOUR
    );
  });

  it("spans the short spring-forward day", () => {
    // Europe/Paris spring-forward: Mar 30 2025 has 23 h — local noon is
    // 11 h of real time after local midnight.
    const { startMs, endMs } = todayRange(new Date(2025, 2, 30, 12, 0));
    expect(endMs - startMs).toBe(11 * HOUR);
    expect(toStartOfDay(new Date(2025, 2, 31)).getTime() - startMs).toBe(
      23 * HOUR
    );
  });
});

// Roadmap item 24: the selected range's half-open window, shared by the
// donut and the timeline queries.
describe("rangeWindowMs", () => {
  const HOUR = 3_600_000;

  it("spans a single day from local midnight to the next midnight", () => {
    const day = new CalendarDate(2026, 1, 15);
    const window = rangeWindowMs({ start: day, end: day });

    expect(window).not.toBeNull();
    if (!window) return;
    const start = new Date(window.startMs);
    expect([start.getFullYear(), start.getMonth(), start.getDate()]).toEqual([
      2026,
      0,
      15,
    ]);
    expect([start.getHours(), start.getMinutes(), start.getSeconds()]).toEqual(
      [0, 0, 0]
    );
    expect(window.endMs - window.startMs).toBe(24 * HOUR);
    // The inclusive end day, for display labels.
    expect([
      window.endDay.getFullYear(),
      window.endDay.getMonth(),
      window.endDay.getDate(),
    ]).toEqual([2026, 0, 15]);
  });

  it("spans a multi-day range through the day after the last day", () => {
    const window = rangeWindowMs({
      start: new CalendarDate(2026, 1, 10),
      end: new CalendarDate(2026, 1, 12),
    });

    expect(window).not.toBeNull();
    if (!window) return;
    expect(window.endMs - window.startMs).toBe(3 * 24 * HOUR);
    expect(window.endDay.getDate()).toBe(12);
  });

  it("uses real DST-correct day spans", () => {
    const fallBack = rangeWindowMs({
      start: new CalendarDate(2025, 10, 26),
      end: new CalendarDate(2025, 10, 26),
    });
    expect(fallBack).not.toBeNull();
    if (fallBack) {
      expect(fallBack.endMs - fallBack.startMs).toBe(25 * HOUR);
    }

    const springForward = rangeWindowMs({
      start: new CalendarDate(2025, 3, 30),
      end: new CalendarDate(2025, 3, 30),
    });
    expect(springForward).not.toBeNull();
    if (springForward) {
      expect(springForward.endMs - springForward.startMs).toBe(23 * HOUR);
    }
  });

  it("returns null without a start day", () => {
    expect(rangeWindowMs(undefined)).toBeNull();
    // Defensive cast: bits-ui types forbid a missing start, but the guard
    // covers it at runtime anyway.
    expect(
      rangeWindowMs({ start: undefined, end: undefined } as unknown as DateRange)
    ).toBeNull();
  });
});

describe("presetRange", () => {
  it("day preset returns the anchor day", () => {
    const { start, end } = presetRange("day", new Date(2026, 0, 15));
    expect(start.toString()).toBe("2026-01-15");
    expect(end.toString()).toBe("2026-01-15");
  });

  it("week preset is Monday-first", () => {
    // 2026-01-15 is a Thursday → Mon Jan 12 – Sun Jan 18.
    const thursday = presetRange("week", new Date(2026, 0, 15));
    expect(thursday.start.toString()).toBe("2026-01-12");
    expect(thursday.end.toString()).toBe("2026-01-18");

    // A Sunday anchor stays in the week that ends on it.
    const sunday = presetRange("week", new Date(2026, 0, 18));
    expect(sunday.start.toString()).toBe("2026-01-12");
    expect(sunday.end.toString()).toBe("2026-01-18");

    // A Monday anchor starts its own week.
    const monday = presetRange("week", new Date(2026, 0, 12));
    expect(monday.start.toString()).toBe("2026-01-12");
    expect(monday.end.toString()).toBe("2026-01-18");
  });

  it("week preset rolls month and year boundaries in both directions", () => {
    // 2026-03-01 is a Sunday → the week reaches back into February.
    const marchFirst = presetRange("week", new Date(2026, 2, 1));
    expect(marchFirst.start.toString()).toBe("2026-02-23");
    expect(marchFirst.end.toString()).toBe("2026-03-01");

    // 2026-12-30 is a Wednesday → the week reaches into January 2027.
    const yearEnd = presetRange("week", new Date(2026, 11, 30));
    expect(yearEnd.start.toString()).toBe("2026-12-28");
    expect(yearEnd.end.toString()).toBe("2027-01-03");
  });

  it("month preset spans the whole calendar month", () => {
    // A mid-month anchor still gets day 1 through the last day.
    const december = presetRange("month", new Date(2026, 11, 15));
    expect(december.start.toString()).toBe("2026-12-01");
    expect(december.end.toString()).toBe("2026-12-31");

    // 28- vs 29-day Februaries and 30- vs 31-day months.
    expect(presetRange("month", new Date(2026, 1, 10)).end.toString()).toBe(
      "2026-02-28"
    );
    expect(presetRange("month", new Date(2028, 1, 10)).end.toString()).toBe(
      "2028-02-29"
    );
    expect(presetRange("month", new Date(2026, 3, 5)).end.toString()).toBe(
      "2026-04-30"
    );
    expect(presetRange("month", new Date(2026, 6, 5)).end.toString()).toBe(
      "2026-07-31"
    );
  });

  it("year preset spans January 1 through December 31", () => {
    const { start, end } = presetRange("year", new Date(2026, 6, 4));
    expect(start.toString()).toBe("2026-01-01");
    expect(end.toString()).toBe("2026-12-31");
  });

  it("preset windows are gap-free and DST-correct via rangeWindowMs", () => {
    const HOUR = 3_600_000;

    // The week containing 2026-03-29 (spring forward): Mon Mar 23 – Sun
    // Mar 29, window ends Mon Mar 30 00:00 → six 24 h days plus one 23 h.
    const springWeek = rangeWindowMs(presetRange("week", new Date(2026, 2, 27)));
    expect(springWeek).not.toBeNull();
    if (springWeek) {
      expect(springWeek.endMs - springWeek.startMs).toBe(6 * 24 * HOUR + 23 * HOUR);
    }

    // Full years crossing both DST transitions net out to exact day counts.
    const year2026 = rangeWindowMs(presetRange("year", new Date(2026, 5, 1)));
    expect(year2026).not.toBeNull();
    if (year2026) {
      expect(year2026.endMs - year2026.startMs).toBe(365 * 24 * HOUR);
    }
    const leap2028 = rangeWindowMs(presetRange("year", new Date(2028, 5, 1)));
    expect(leap2028).not.toBeNull();
    if (leap2028) {
      expect(leap2028.endMs - leap2028.startMs).toBe(366 * 24 * HOUR);
    }
  });
});

describe("refreshTimeline", () => {
  it("queries the selected day's window and fills the stores", async () => {
    const calls: Array<{ cmd: string; args: TimelineArgs }> = [];
    const session = {
      id: 1,
      startMs: 0,
      endMs: 1,
      appName: "Code",
      title: "main.rs",
      isIdle: false,
      category: "Focus",
    };
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as TimelineArgs });
      return [session];
    });

    selectDay(2026, 1, 15);
    await refreshTimeline();

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_timeline_sessions");
    const start = new Date(calls[0].args.startTime);
    expect([start.getFullYear(), start.getMonth(), start.getDate()]).toEqual([
      2026,
      0,
      15,
    ]);
    expect(calls[0].args.endTime - calls[0].args.startTime).toBe(24 * 3600_000);

    expect(get(timelineSessions)).toEqual([session]);
    expect(get(timelineLoading)).toBe(false);
    expect(get(timelineError)).toBe("");
  });

  it("surfaces backend failures in the timeline error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshTimeline();

    expect(get(timelineError)).toContain("db exploded");
    expect(get(timelineLoading)).toBe(false);
    expect(get(timelineSessions)).toEqual([]);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    const stale = {
      id: 1,
      startMs: 0,
      endMs: 1,
      appName: "Stale",
      title: "",
      isIdle: false,
      category: "",
    };
    const fresh = { ...stale, id: 2, appName: "Fresh" };
    // The first query stays pending until the test resolves it — a slow
    // response that lands after a newer one must not win.
    let resolveStale!: (sessions: typeof stale[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        return new Promise((resolve) => {
          resolveStale = resolve;
        });
      }
      return [fresh];
    });

    selectDay(2026, 1, 15);
    const first = refreshTimeline();
    selectDay(2026, 1, 16);
    const second = refreshTimeline();

    await second;
    expect(get(timelineSessions)).toEqual([fresh]);

    resolveStale([stale]);
    await first;

    // The late stale response is dropped instead of overwriting the fresh day.
    expect(get(timelineSessions)).toEqual([fresh]);
    expect(get(timelineLoading)).toBe(false);
    expect(calls).toBe(2);
  });
});

// Roadmap item 25: the calendar's month window and per-day totals.
describe("monthWindowMs", () => {
  it("spans a 31-day month from the first local midnight to the next month's first", () => {
    const { startMs, endMs, dayStarts } = monthWindowMs(new Date(2026, 0, 15, 14, 30));
    expect(dayStarts).toHaveLength(31);
    expect(startMs).toBe(new Date(2026, 0, 1).getTime());
    expect(endMs).toBe(new Date(2026, 1, 1).getTime());
    // Every entry is a local midnight.
    for (const ms of dayStarts) {
      const d = new Date(ms);
      expect([d.getHours(), d.getMinutes(), d.getSeconds()]).toEqual([0, 0, 0]);
    }
  });

  it("handles 30-day, common and leap Februarys", () => {
    expect(monthWindowMs(new Date(2026, 3, 10)).dayStarts).toHaveLength(30);
    expect(monthWindowMs(new Date(2026, 1, 10)).dayStarts).toHaveLength(28);
    expect(monthWindowMs(new Date(2028, 1, 10)).dayStarts).toHaveLength(29);
  });

  it("rolls December over to January", () => {
    const { dayStarts, endMs } = monthWindowMs(new Date(2026, 11, 15));
    expect(dayStarts).toHaveLength(31);
    expect(endMs).toBe(new Date(2027, 0, 1).getTime());
  });

  it("uses real DST-correct day lengths (Europe/Paris)", () => {
    const HOUR = 3_600_000;
    // dayStarts[i] is the midnight of day i + 1, so day D spans
    // dayStarts[D] - dayStarts[D - 1].
    // Spring forward: March 29, 2026 has 23 h.
    const march = monthWindowMs(new Date(2026, 2, 29, 12, 0));
    expect(march.dayStarts[29] - march.dayStarts[28]).toBe(23 * HOUR);
    // Fall back: October 25, 2026 has 25 h.
    const october = monthWindowMs(new Date(2026, 9, 25, 12, 0));
    expect(october.dayStarts[25] - october.dayStarts[24]).toBe(25 * HOUR);
  });
});

describe("refreshCalendar", () => {
  it("queries the month's day windows and fills the totals map", async () => {
    const calls: Array<{ cmd: string; args: DailyTotalsArgs }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as DailyTotalsArgs });
      return [
        { dayStartMs: new Date(2026, 0, 1).getTime(), totalMs: 90 * 60_000 },
        { dayStartMs: new Date(2026, 0, 2).getTime(), totalMs: 0 },
      ];
    });

    await refreshCalendar(new Date(2026, 0, 15, 14, 30));

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_daily_totals");
    expect(calls[0].args.dayStarts).toHaveLength(31);
    expect(calls[0].args.dayStarts[0]).toBe(new Date(2026, 0, 1).getTime());
    expect(calls[0].args.endMs).toBe(new Date(2026, 1, 1).getTime());

    // The map is keyed by dayStartMs so the grid can look days up by their
    // local midnight; zero-total days are kept as zeros.
    const totals = get(dailyTotals);
    expect(totals.size).toBe(2);
    expect(totals.get(new Date(2026, 0, 1).getTime())).toBe(90 * 60_000);
    expect(totals.get(new Date(2026, 0, 2).getTime())).toBe(0);
    expect(get(calendarLoading)).toBe(false);
    expect(get(calendarError)).toBe("");
  });

  it("surfaces backend failures but keeps the previous totals", async () => {
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        return [{ dayStartMs: 1, totalMs: 5 }];
      }
      throw new Error("db exploded");
    });

    await refreshCalendar(new Date(2026, 0, 15));
    expect(get(dailyTotals).get(1)).toBe(5);

    await refreshCalendar(new Date(2026, 0, 15));

    expect(get(calendarError)).toContain("db exploded");
    // Anti-flicker: a failed refresh must not wipe the totals already
    // rendered — the grid keeps showing the last good data.
    expect(get(dailyTotals).get(1)).toBe(5);
    expect(get(calendarLoading)).toBe(false);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    let resolveStale!: (totals: DailyTotal[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        // The first query stays pending until the test resolves it — a
        // slow response that lands after a newer one must not win.
        return new Promise<DailyTotal[]>((resolve) => {
          resolveStale = resolve;
        });
      }
      return [{ dayStartMs: 2, totalMs: 20 }];
    });

    const first = refreshCalendar(new Date(2026, 0, 15));
    const second = refreshCalendar(new Date(2026, 1, 15));

    await second;
    expect(get(dailyTotals).get(2)).toBe(20);

    resolveStale([{ dayStartMs: 1, totalMs: 10 }]);
    await first;

    // The late stale response is dropped instead of overwriting the fresh
    // month's totals.
    expect(get(dailyTotals).size).toBe(1);
    expect(get(dailyTotals).get(1)).toBeUndefined();
    expect(get(calendarLoading)).toBe(false);
    expect(calls).toBe(2);
  });
});

// Roadmap item 27: the trends window, the refresh path and the pure
// bucketing functions the page renders.
describe("trendsWindowMs", () => {
  it("spans 30 calendar days ending today, midnight-aligned", () => {
    const { startMs, endMs } = trendsWindowMs(new Date(2026, 0, 15, 14, 30));
    const start = new Date(startMs);
    expect([start.getFullYear(), start.getMonth(), start.getDate()]).toEqual([
      2025,
      11,
      17,
    ]);
    expect([start.getHours(), start.getMinutes(), start.getSeconds()]).toEqual(
      [0, 0, 0]
    );
    const end = new Date(endMs);
    expect([end.getFullYear(), end.getMonth(), end.getDate()]).toEqual([
      2026,
      0,
      16,
    ]);
    expect(endMs - startMs).toBe(30 * 24 * 3600_000);
  });

  it("rolls a January anchor back into the previous year", () => {
    const { startMs, endMs } = trendsWindowMs(new Date(2026, 0, 5, 9, 0));
    expect(startMs).toBe(new Date(2025, 11, 7).getTime());
    expect(endMs).toBe(new Date(2026, 0, 6).getTime());
  });

  it("is DST-correct: a window containing the fall-back is one real hour longer", () => {
    // Europe/Paris falls back on 2026-10-25. Anchoring mid-October keeps
    // that day inside the 30-day span, so the real-time length is 30 days
    // + 1 h — the window boundaries themselves are still local midnights.
    const { startMs, endMs } = trendsWindowMs(new Date(2026, 9, 26, 12, 0));
    expect(endMs - startMs).toBe(30 * 24 * 3600_000 + 3600_000);
  });
});

describe("refreshTrends", () => {
  it("queries the trailing 30-day window and fills the stores", async () => {
    const calls: Array<{ cmd: string; args: TrendsArgs }> = [];
    const session = trend("Code", new Date(2026, 0, 15, 9, 0).getTime(), 30 * 60_000, "main.rs");
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as TrendsArgs });
      return [session];
    });

    await refreshTrends(new Date(2026, 0, 15, 14, 30));

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_trends_sessions");
    expect(calls[0].args.startTime).toBe(new Date(2025, 11, 17).getTime());
    expect(calls[0].args.endTime).toBe(new Date(2026, 0, 16).getTime());

    expect(get(trendsSessions)).toEqual([session]);
    expect(get(trendsLoading)).toBe(false);
    expect(get(trendsError)).toBe("");
  });

  it("surfaces backend failures in the trends error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshTrends(new Date(2026, 0, 15, 14, 30));

    expect(get(trendsError)).toContain("db exploded");
    expect(get(trendsLoading)).toBe(false);
    expect(get(trendsSessions)).toEqual([]);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    const fresh = trend("Fresh", 1, 60_000);
    let resolveStale!: (sessions: TrendSession[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        // The first query stays pending until the test resolves it — a
        // slow response that lands after a newer one must not win.
        return new Promise<TrendSession[]>((resolve) => {
          resolveStale = resolve;
        });
      }
      return [fresh];
    });

    const first = refreshTrends(new Date(2026, 0, 15, 14, 30));
    const second = refreshTrends(new Date(2026, 1, 15, 14, 30));

    await second;
    expect(get(trendsSessions)).toEqual([fresh]);

    resolveStale([trend("Stale", 2, 60_000)]);
    await first;

    // The late stale response is dropped instead of overwriting the fresh
    // window's sessions.
    expect(get(trendsSessions)).toEqual([fresh]);
    expect(get(trendsLoading)).toBe(false);
    expect(calls).toBe(2);
  });
});

describe("bucketByHour", () => {
  it("returns 24 zeroed buckets and sums whole sessions by local start hour", () => {
    const buckets = bucketByHour([
      trend("A", new Date(2026, 0, 15, 9, 30).getTime(), 30 * 60_000),
      trend("B", new Date(2026, 0, 15, 9, 45).getTime(), 60 * 60_000),
      trend("C", new Date(2026, 0, 15, 14, 0).getTime(), 15 * 60_000),
    ]);

    expect(buckets).toHaveLength(24);
    expect(buckets.map((b) => b.index)).toEqual(Array.from({ length: 24 }, (_, i) => i));
    expect(buckets[9].totalMs).toBe(90 * 60_000);
    expect(buckets[14].totalMs).toBe(15 * 60_000);
    expect(buckets.filter((b) => b.totalMs > 0)).toHaveLength(2);
  });

  it("attributes a midnight-crossing session whole to its start hour", () => {
    // Starts 23:30, ends 00:30 the next day: the whole hour belongs to the
    // session's start — no bucketing by end time anywhere.
    const buckets = bucketByHour([
      trend("A", new Date(2026, 0, 15, 23, 30).getTime(), 60 * 60_000),
    ]);

    expect(buckets[23].totalMs).toBe(60 * 60_000);
    expect(buckets[0].totalMs).toBe(0);
  });

  it("is DST-correct on local clock hours (Europe/Paris)", () => {
    // Spring forward 2026-03-29: local 02:00–03:00 never exists. UTC 00:30
    // is local 01:30 (CET), UTC 01:30 is local 03:30 (CEST) — hour 2 stays
    // empty and nothing is shifted by a fixed offset.
    const buckets = bucketByHour([
      trend("A", Date.UTC(2026, 2, 29, 0, 30), 30 * 60_000),
      trend("B", Date.UTC(2026, 2, 29, 1, 30), 30 * 60_000),
    ]);

    expect(buckets[1].totalMs).toBe(30 * 60_000);
    expect(buckets[2].totalMs).toBe(0);
    expect(buckets[3].totalMs).toBe(30 * 60_000);
  });

  it("sums the repeated 2 o'clock hour on the fall-back day", () => {
    // Fall back 2026-10-25: local 02:30 exists twice (CET then CEST). Both
    // occurrences land in bucket 2 — exactly what the chart wants.
    const buckets = bucketByHour([
      trend("A", new Date(2026, 9, 25, 2, 30).getTime(), 30 * 60_000),
      trend("B", new Date(2026, 9, 25, 2, 30).getTime() + 3600_000, 30 * 60_000),
    ]);

    expect(buckets[2].totalMs).toBe(60 * 60_000);
  });

  it("answers 24 zeroed buckets for no sessions", () => {
    const buckets = bucketByHour([]);
    expect(buckets).toHaveLength(24);
    expect(buckets.every((b) => b.totalMs === 0)).toBe(true);
  });
});

describe("bucketByDayOfWeek", () => {
  it("returns 7 zeroed buckets and maps Sunday to the last one (ISO Monday-first)", () => {
    // 2026-01-04 is a Sunday, 2026-01-05 a Monday.
    const buckets = bucketByDayOfWeek([
      trend("A", new Date(2026, 0, 4, 10, 0).getTime(), 30 * 60_000), // Sunday
      trend("B", new Date(2026, 0, 5, 10, 0).getTime(), 45 * 60_000), // Monday
      trend("C", new Date(2026, 0, 5, 15, 0).getTime(), 15 * 60_000), // Monday
    ]);

    expect(buckets).toHaveLength(7);
    expect(buckets.map((b) => b.index)).toEqual([0, 1, 2, 3, 4, 5, 6]);
    expect(buckets[6].totalMs).toBe(30 * 60_000); // Sunday → index 6
    expect(buckets[0].totalMs).toBe(60 * 60_000); // Monday → index 0
    expect(buckets.filter((b) => b.totalMs > 0)).toHaveLength(2);
  });

  it("answers 7 zeroed buckets for no sessions", () => {
    const buckets = bucketByDayOfWeek([]);
    expect(buckets).toHaveLength(7);
    expect(buckets.every((b) => b.totalMs === 0)).toBe(true);
  });
});

describe("topFocusBlocks", () => {
  it("returns the five longest sessions, ties broken by earlier start", () => {
    const sessions = [
      trend("Short", new Date(2026, 0, 15, 8, 0).getTime(), 10 * 60_000),
      trend("Tie-late", new Date(2026, 0, 15, 10, 0).getTime(), 50 * 60_000),
      trend("Tie-early", new Date(2026, 0, 15, 9, 0).getTime(), 50 * 60_000),
      trend("Longest", new Date(2026, 0, 15, 7, 0).getTime(), 90 * 60_000),
      trend("Fourth", new Date(2026, 0, 15, 12, 0).getTime(), 40 * 60_000),
      trend("Fifth", new Date(2026, 0, 15, 13, 0).getTime(), 30 * 60_000),
      trend("Sixth", new Date(2026, 0, 15, 14, 0).getTime(), 20 * 60_000),
    ];

    const blocks = topFocusBlocks(sessions);

    expect(blocks.map((b) => b.appName)).toEqual([
      "Longest",
      "Tie-early",
      "Tie-late",
      "Fourth",
      "Fifth",
    ]);
    expect(blocks[0].durationMs).toBe(90 * 60_000);
  });

  it("keeps input order for full ties (stable sort over the backend's (start, id) order)", () => {
    const start = new Date(2026, 0, 15, 9, 0).getTime();
    const first = trend("First", start, 60 * 60_000);
    const second = trend("Second", start, 60 * 60_000);

    expect(topFocusBlocks([first, second], 2)).toEqual([first, second]);
    expect(topFocusBlocks([second, first], 2)).toEqual([second, first]);
  });

  it("honours the count limit and never mutates the input", () => {
    const sessions = [
      trend("A", 1, 30 * 60_000),
      trend("B", 2, 60 * 60_000),
      trend("C", 3, 15 * 60_000),
    ];
    const input = [...sessions];

    expect(topFocusBlocks(sessions, 2).map((b) => b.appName)).toEqual(["B", "A"]);
    expect(sessions).toEqual(input);
  });

  it("answers an empty list for no sessions", () => {
    expect(topFocusBlocks([])).toEqual([]);
  });
});

describe("countAppSwitches", () => {
  it("counts adjacent app changes; the first session never counts", () => {
    expect(
      countAppSwitches([
        trend("A", 1, 60_000),
        trend("A", 2, 60_000), // same app: no switch
        trend("B", 3, 60_000),
        trend("C", 4, 60_000),
      ])
    ).toBe(2);
  });

  it("answers zero for none or a single session", () => {
    expect(countAppSwitches([])).toBe(0);
    expect(countAppSwitches([trend("A", 1, 60_000)])).toBe(0);
  });
});

// Roadmap item 28: the per-app and per-category detail pages share the
// trends window and session shape; these cover the day bucketing, the
// top-groups ranking and the two refresh paths.
describe("dayStartsInWindow", () => {
  it("returns 30 local midnights ending today, aligned with the trends window", () => {
    const now = new Date(2026, 0, 15, 14, 30);
    const dayStarts = dayStartsInWindow(now);

    expect(dayStarts).toHaveLength(30);
    const { startMs, endMs } = trendsWindowMs(now);
    expect(dayStarts[0]).toBe(startMs);
    // The last entry is today's midnight and the day after it is exactly
    // the window's exclusive end (an ordinary day: 24 h).
    expect(dayStarts[29]).toBe(new Date(2026, 0, 15).getTime());
    expect(endMs - dayStarts[29]).toBe(24 * 3_600_000);
    for (const ms of dayStarts) {
      const d = new Date(ms);
      expect([d.getHours(), d.getMinutes(), d.getSeconds(), d.getMilliseconds()]).toEqual([
        0,
        0,
        0,
        0,
      ]);
    }
  });

  it("is DST-correct: consecutive entries differ by the real day length", () => {
    const HOUR = 3_600_000;
    // Europe/Paris falls back on 2026-10-25; anchoring mid-October keeps
    // that day inside the span, so one pair of consecutive midnights is
    // 25 h apart while all others are 24 h.
    const dayStarts = dayStartsInWindow(new Date(2026, 9, 26, 12, 0));
    const lengths = dayStarts
      .slice(1)
      .map((ms, i) => (ms - dayStarts[i]) / HOUR);
    expect(lengths.filter((h) => h === 25)).toHaveLength(1);
    expect(lengths.filter((h) => h === 24)).toHaveLength(28);
  });
});

describe("bucketByDay", () => {
  const dayStarts = dayStartsInWindow(new Date(2026, 0, 15, 12, 0));

  it("keys every day with zero and sums sessions by their local start day", () => {
    const totals = bucketByDay(
      [
        trend("A", new Date(2026, 0, 15, 9, 0).getTime(), 30 * 60_000),
        trend("B", new Date(2026, 0, 15, 18, 0).getTime(), 60 * 60_000),
        trend("C", new Date(2026, 0, 10, 8, 0).getTime(), 15 * 60_000),
      ],
      dayStarts
    );

    expect(totals.size).toBe(30);
    expect(totals.get(new Date(2026, 0, 15).getTime())).toBe(90 * 60_000);
    expect(totals.get(new Date(2026, 0, 10).getTime())).toBe(15 * 60_000);
    // Days without activity stay as zeros, not missing keys.
    expect(totals.get(new Date(2026, 0, 14).getTime())).toBe(0);
  });

  it("attributes a midnight-crossing session whole to its start day", () => {
    // Starts 23:30 on the 14th, ends 00:30 on the 15th: the whole hour
    // belongs to the start day — no bucketing by end time anywhere.
    const totals = bucketByDay(
      [trend("A", new Date(2026, 0, 14, 23, 30).getTime(), 60 * 60_000)],
      dayStarts
    );

    expect(totals.get(new Date(2026, 0, 14).getTime())).toBe(60 * 60_000);
    expect(totals.get(new Date(2026, 0, 15).getTime())).toBe(0);
  });

  it("ignores a session that starts outside the day starts (defensive)", () => {
    const totals = bucketByDay(
      [trend("A", new Date(2025, 11, 1, 9, 0).getTime(), 30 * 60_000)],
      dayStarts
    );

    expect(totals.size).toBe(30);
    expect([...totals.values()].every((ms) => ms === 0)).toBe(true);
  });

  it("answers all zeros for no sessions", () => {
    const totals = bucketByDay([], dayStarts);

    expect(totals.size).toBe(30);
    expect([...totals.values()].every((ms) => ms === 0)).toBe(true);
  });
});

describe("topGroups", () => {
  it("sums per key and sorts by total descending, ties by name ascending", () => {
    const groups = topGroups(
      [
        trend("Code", 1, 30 * 60_000, "main.rs"),
        trend("Code", 2, 30 * 60_000, "lib.rs"),
        trend("Firefox", 3, 90 * 60_000, ""),
        trend("Code", 4, 30 * 60_000, "main.rs"),
      ],
      5,
      "title"
    );

    // main.rs: 60m, lib.rs: 30m, "" (Firefox): 90m → sorted by total,
    // then name ascending on ties.
    expect(groups).toEqual([
      { name: "", totalMs: 90 * 60_000 },
      { name: "main.rs", totalMs: 60 * 60_000 },
      { name: "lib.rs", totalMs: 30 * 60_000 },
    ]);
  });

  it("breaks total ties by name ascending, not input order", () => {
    const groups = topGroups(
      [
        trend("A", 1, 60_000, "zeta"),
        trend("B", 2, 60_000, "alpha"),
        trend("C", 3, 60_000, "mid"),
      ],
      5,
      "title"
    );

    expect(groups.map((g) => g.name)).toEqual(["alpha", "mid", "zeta"]);
  });

  it("honours the count limit, groups by appName and never mutates the input", () => {
    const sessions = [
      trend("Code", 1, 30 * 60_000, "t"),
      trend("Firefox", 2, 60 * 60_000, "t"),
      trend("Code", 3, 15 * 60_000, "t"),
    ];
    const input = [...sessions];

    expect(topGroups(sessions, 1, "appName")).toEqual([
      { name: "Firefox", totalMs: 60 * 60_000 },
    ]);
    expect(sessions).toEqual(input);
  });

  it("answers an empty list for no sessions", () => {
    expect(topGroups([], 5, "title")).toEqual([]);
  });
});

describe("refreshCategories", () => {
  const work: Category = {
    id: 7,
    name: "Work",
    color: "#3b82f6",
    productivityLevel: "productive",
  };

  it("loads every category and fills the store", async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      return [work];
    });

    await refreshCategories();

    expect(calls).toEqual(["get_categories"]);
    expect(get(categories)).toEqual([work]);
    expect(get(categoriesLoading)).toBe(false);
    expect(get(categoriesError)).toBe("");
  });

  it("surfaces backend failures in the categories error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshCategories();

    expect(get(categoriesError)).toContain("db exploded");
    expect(get(categories)).toEqual([]);
    expect(get(categoriesLoading)).toBe(false);
  });
});

describe("refreshAppDetail", () => {
  it("queries the app's sessions over the trailing 30-day window", async () => {
    const calls: Array<{ cmd: string; args: AppDetailArgs }> = [];
    const session = trend("Code", new Date(2026, 0, 15, 9, 0).getTime(), 30 * 60_000, "main.rs");
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as AppDetailArgs });
      return [session];
    });

    await refreshAppDetail("Code", new Date(2026, 0, 15, 14, 30));

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_app_sessions");
    expect(calls[0].args.appName).toBe("Code");
    // Same window as trends: 30 calendar days ending today.
    expect(calls[0].args.startTime).toBe(new Date(2025, 11, 17).getTime());
    expect(calls[0].args.endTime).toBe(new Date(2026, 0, 16).getTime());

    expect(get(appDetailSessions)).toEqual([session]);
    expect(get(appDetailLoading)).toBe(false);
    expect(get(appDetailError)).toBe("");
  });

  it("surfaces backend failures in the app-detail error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshAppDetail("Code", new Date(2026, 0, 15, 14, 30));

    expect(get(appDetailError)).toContain("db exploded");
    expect(get(appDetailSessions)).toEqual([]);
    expect(get(appDetailLoading)).toBe(false);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    const fresh = trend("Fresh", 1, 60_000);
    let resolveStale!: (sessions: TrendSession[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        // The first query stays pending until the test resolves it — a
        // slow response that lands after a newer one must not win.
        return new Promise<TrendSession[]>((resolve) => {
          resolveStale = resolve;
        });
      }
      return [fresh];
    });

    const first = refreshAppDetail("Code", new Date(2026, 0, 15, 14, 30));
    const second = refreshAppDetail("Code", new Date(2026, 1, 15, 14, 30));

    await second;
    expect(get(appDetailSessions)).toEqual([fresh]);

    resolveStale([trend("Stale", 2, 60_000)]);
    await first;

    // The late stale response is dropped instead of overwriting the fresh
    // app's sessions.
    expect(get(appDetailSessions)).toEqual([fresh]);
    expect(get(appDetailLoading)).toBe(false);
    expect(calls).toBe(2);
  });

  it("clears the previous app's sessions when a new request starts", async () => {
    // Simulates a route change: the module-level store still holds the
    // previous app's sessions when the new page starts loading.
    appDetailSessions.set([trend("Previous", 1, 60_000)]);

    let release!: (sessions: TrendSession[]) => void;
    mockIPC(
      () =>
        new Promise<TrendSession[]>((resolve) => {
          release = resolve;
        })
    );

    const pending = refreshAppDetail("Code", new Date(2026, 0, 15, 14, 30));

    // While the request is in flight the old sessions must be gone, or the
    // page renders another app's totals under this app's header.
    expect(get(appDetailSessions)).toEqual([]);
    expect(get(appDetailLoading)).toBe(true);

    release([trend("Code", 2, 60_000)]);
    await pending;
    expect(get(appDetailSessions)).toEqual([trend("Code", 2, 60_000)]);
  });
});

describe("refreshCategoryDetail", () => {
  it("queries the category's sessions over the trailing 30-day window", async () => {
    const calls: Array<{ cmd: string; args: CategoryDetailArgs }> = [];
    const session = trend("Code", new Date(2026, 0, 15, 9, 0).getTime(), 45 * 60_000, "main.rs");
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as CategoryDetailArgs });
      return [session];
    });

    await refreshCategoryDetail(7, new Date(2026, 0, 15, 14, 30));

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_category_sessions");
    expect(calls[0].args.categoryId).toBe(7);
    expect(calls[0].args.startTime).toBe(new Date(2025, 11, 17).getTime());
    expect(calls[0].args.endTime).toBe(new Date(2026, 0, 16).getTime());

    expect(get(categoryDetailSessions)).toEqual([session]);
    expect(get(categoryDetailLoading)).toBe(false);
    expect(get(categoryDetailError)).toBe("");
  });

  it("surfaces backend failures in the category-detail error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshCategoryDetail(7, new Date(2026, 0, 15, 14, 30));

    expect(get(categoryDetailError)).toContain("db exploded");
    expect(get(categoryDetailSessions)).toEqual([]);
    expect(get(categoryDetailLoading)).toBe(false);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    const fresh = trend("Fresh", 1, 60_000);
    let resolveStale!: (sessions: TrendSession[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        // The first query stays pending until the test resolves it — a
        // slow response that lands after a newer one must not win.
        return new Promise<TrendSession[]>((resolve) => {
          resolveStale = resolve;
        });
      }
      return [fresh];
    });

    const first = refreshCategoryDetail(7, new Date(2026, 0, 15, 14, 30));
    const second = refreshCategoryDetail(8, new Date(2026, 1, 15, 14, 30));

    await second;
    expect(get(categoryDetailSessions)).toEqual([fresh]);

    resolveStale([trend("Stale", 2, 60_000)]);
    await first;

    // The late stale response is dropped instead of overwriting the fresh
    // category's sessions.
    expect(get(categoryDetailSessions)).toEqual([fresh]);
    expect(get(categoryDetailLoading)).toBe(false);
    expect(calls).toBe(2);
  });

  it("clears the previous category's sessions when a new request starts", async () => {
    categoryDetailSessions.set([trend("Previous", 1, 60_000)]);

    let release!: (sessions: TrendSession[]) => void;
    mockIPC(
      () =>
        new Promise<TrendSession[]>((resolve) => {
          release = resolve;
        })
    );

    const pending = refreshCategoryDetail(7, new Date(2026, 0, 15, 14, 30));

    expect(get(categoryDetailSessions)).toEqual([]);
    expect(get(categoryDetailLoading)).toBe(true);

    release([trend("Work", 2, 60_000)]);
    await pending;
    expect(get(categoryDetailSessions)).toEqual([trend("Work", 2, 60_000)]);
  });
});

describe("refreshSearch", () => {
  it("queries search_activity with the term and the default limit", async () => {
    const calls: Array<{ cmd: string; args: SearchArgs }> = [];
    const session = trend("Code", new Date(2026, 0, 15, 9, 0).getTime(), 30 * 60_000, "main.rs");
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as SearchArgs });
      return [session];
    });

    await refreshSearch("main");

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("search_activity");
    expect(calls[0].args.term).toBe("main");
    expect(calls[0].args.limit).toBe(SEARCH_RESULT_LIMIT);

    expect(get(searchResults)).toEqual([session]);
    expect(get(searchLoading)).toBe(false);
    expect(get(searchError)).toBe("");
  });

  it("passes an explicit limit through to the backend", async () => {
    const calls: Array<{ cmd: string; args: SearchArgs }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as SearchArgs });
      return [];
    });

    await refreshSearch("code", 10);

    expect(calls[0].args.term).toBe("code");
    expect(calls[0].args.limit).toBe(10);
  });

  it("surfaces backend failures in the search error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshSearch("code");

    expect(get(searchError)).toContain("db exploded");
    expect(get(searchResults)).toEqual([]);
    expect(get(searchLoading)).toBe(false);
  });

  it("ignores a stale response when a newer search is in flight", async () => {
    const fresh = trend("Fresh", 1, 60_000);
    let resolveStale!: (sessions: TrendSession[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        // The first query stays pending until the test resolves it — a
        // slow response that lands after a newer one must not win.
        return new Promise<TrendSession[]>((resolve) => {
          resolveStale = resolve;
        });
      }
      return [fresh];
    });

    const first = refreshSearch("stale-term");
    const second = refreshSearch("fresh-term");

    await second;
    expect(get(searchResults)).toEqual([fresh]);

    resolveStale([trend("Stale", 2, 60_000)]);
    await first;

    // The late stale response is dropped instead of overwriting the
    // newer search's results.
    expect(get(searchResults)).toEqual([fresh]);
    expect(get(searchLoading)).toBe(false);
    expect(calls).toBe(2);
  });

  it("clears the previous term's results when a new request starts", async () => {
    // Simulates a route change: the module-level store still holds the
    // previous term's matches when the new search starts loading.
    searchResults.set([trend("Previous", 1, 60_000)]);

    let release!: (sessions: TrendSession[]) => void;
    mockIPC(
      () =>
        new Promise<TrendSession[]>((resolve) => {
          release = resolve;
        })
    );

    const pending = refreshSearch("code");

    // While the request is in flight the old matches must be gone, or the
    // page renders another query's results under this one's query.
    expect(get(searchResults)).toEqual([]);
    expect(get(searchLoading)).toBe(true);

    release([trend("Code", 2, 60_000)]);
    await pending;
    expect(get(searchResults)).toEqual([trend("Code", 2, 60_000)]);
  });
});

// Roadmap item 30: the Monday-first week window, the refresh path and the
// store discipline the weekly page relies on.
describe("weekWindowMs", () => {
  it("starts the week containing a mid-week anchor on its Monday", () => {
    // Thursday 2026-01-15 14:30 → Monday 2026-01-12 … Sunday 2026-01-18.
    const { dayStarts, endMs } = weekWindowMs(new Date(2026, 0, 15, 14, 30));
    expect(dayStarts).toHaveLength(7);
    expect(dayStarts[0]).toBe(new Date(2026, 0, 12).getTime());
    expect(dayStarts[6]).toBe(new Date(2026, 0, 18).getTime());
    expect(endMs).toBe(new Date(2026, 0, 19).getTime());
    // Every entry is a local midnight, and the week starts on Monday.
    for (const ms of dayStarts) {
      const d = new Date(ms);
      expect([d.getHours(), d.getMinutes(), d.getSeconds()]).toEqual([0, 0, 0]);
    }
    expect(new Date(dayStarts[0]).getDay()).toBe(1);
  });

  it("rolls a Sunday anchor back to the previous Monday", () => {
    // Sunday 2026-01-11 23:00 → Monday 2026-01-05 … endMs Monday 2026-01-12.
    const { dayStarts, endMs } = weekWindowMs(new Date(2026, 0, 11, 23, 0));
    expect(dayStarts[0]).toBe(new Date(2026, 0, 5).getTime());
    expect(endMs).toBe(new Date(2026, 0, 12).getTime());
  });

  it("rolls a month boundary back into the previous month", () => {
    // Thursday 2026-01-01 → the week starts on 2025-12-29.
    const { dayStarts, endMs } = weekWindowMs(new Date(2026, 0, 1, 12, 0));
    expect(dayStarts[0]).toBe(new Date(2025, 11, 29).getTime());
    expect(endMs).toBe(new Date(2026, 0, 5).getTime());
  });

  it("rolls a year boundary back into the previous year", () => {
    // Wednesday 2025-01-01 → the week starts on 2024-12-30.
    const { dayStarts, endMs } = weekWindowMs(new Date(2025, 0, 1, 12, 0));
    expect(dayStarts[0]).toBe(new Date(2024, 11, 30).getTime());
    expect(dayStarts[6]).toBe(new Date(2025, 0, 5).getTime());
    expect(endMs).toBe(new Date(2025, 0, 6).getTime());
  });

  it("uses real DST-correct day lengths (Europe/Paris)", () => {
    const HOUR = 3_600_000;
    // The DST day is the week's last (Sunday), so it spans
    // dayStarts[6] → endMs: spring forward gives 23 h, fall back 25 h.
    // Spring forward: Sunday March 30, 2025.
    const march = weekWindowMs(new Date(2025, 2, 30, 12, 0));
    expect(march.endMs - march.dayStarts[6]).toBe(23 * HOUR);
    // Fall back: Sunday October 26, 2025.
    const october = weekWindowMs(new Date(2025, 9, 26, 12, 0));
    expect(october.endMs - october.dayStarts[6]).toBe(25 * HOUR);
  });
});

describe("refreshWeeklyReport", () => {
  it("queries the week's day windows and fills the stores", async () => {
    const calls: Array<{ cmd: string; args: WeeklyArgs }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: args as WeeklyArgs });
      return weekly(8 * 3_600_000);
    });

    await refreshWeeklyReport(new Date(2026, 0, 15, 14, 30));

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("get_weekly_report");
    // The Monday-first window of the anchor's week, exactly like the page
    // computes it: 7 local midnights plus the next Monday.
    expect(calls[0].args.dayStarts).toHaveLength(7);
    expect(calls[0].args.dayStarts[0]).toBe(new Date(2026, 0, 12).getTime());
    expect(calls[0].args.endMs).toBe(new Date(2026, 0, 19).getTime());

    expect(get(weeklyReport)).toEqual(weekly(8 * 3_600_000));
    expect(get(weeklyLoading)).toBe(false);
    expect(get(weeklyError)).toBe("");
  });

  it("surfaces backend failures in the weekly error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshWeeklyReport(new Date(2026, 0, 15, 14, 30));

    expect(get(weeklyError)).toContain("db exploded");
    expect(get(weeklyReport)).toBeNull();
    expect(get(weeklyLoading)).toBe(false);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    const fresh = weekly(20);
    let resolveStale!: (report: WeeklyReport) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        // The first query stays pending until the test resolves it — a
        // slow response that lands after a newer one must not win.
        return new Promise<WeeklyReport>((resolve) => {
          resolveStale = resolve;
        });
      }
      return fresh;
    });

    const first = refreshWeeklyReport(new Date(2026, 0, 15, 14, 30));
    const second = refreshWeeklyReport(new Date(2026, 0, 22, 14, 30));

    await second;
    expect(get(weeklyReport)).toEqual(fresh);

    resolveStale(weekly(10));
    await first;

    // The late stale response is dropped instead of overwriting the fresh
    // week's report.
    expect(get(weeklyReport)).toEqual(fresh);
    expect(get(weeklyLoading)).toBe(false);
    expect(calls).toBe(2);
  });

  it("clears the previous week's report when a new request starts", async () => {
    // Simulates a route change: the module-level store still holds the
    // previous week's report when the new page starts loading.
    weeklyReport.set(weekly(999));

    let release!: (report: WeeklyReport) => void;
    mockIPC(
      () =>
        new Promise<WeeklyReport>((resolve) => {
          release = resolve;
        })
    );

    const pending = refreshWeeklyReport(new Date(2026, 0, 15, 14, 30));

    // While the request is in flight the old report must be gone, or the
    // page renders another week's totals under this week's header.
    expect(get(weeklyReport)).toBeNull();
    expect(get(weeklyLoading)).toBe(true);

    const fresh = weekly(7);
    release(fresh);
    await pending;
    expect(get(weeklyReport)).toEqual(fresh);
  });
});

describe("refreshCurrentActivity", () => {
  it("loads the newest activity and its category level", async () => {
    const calls: string[] = [];
    const distracting: CurrentActivity = {
      appName: "Twitter",
      isIdle: false,
      categoryName: "Social",
      productivityLevel: "distracting",
    };
    mockIPC((cmd) => {
      calls.push(cmd);
      return distracting;
    });

    await refreshCurrentActivity();

    expect(calls).toEqual(["get_current_activity"]);
    expect(get(currentActivity)).toEqual(distracting);
    expect(get(currentActivityError)).toBe("");
  });

  it("treats an empty database as null, not a failure", async () => {
    mockIPC(() => null);

    await refreshCurrentActivity();

    expect(get(currentActivity)).toBeNull();
    expect(get(currentActivityError)).toBe("");
  });

  it("surfaces backend failures in the current-activity error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshCurrentActivity();

    expect(get(currentActivityError)).toContain("db exploded");
  });
});

describe("refreshCategorizationRules", () => {
  const rule = (id: number): import("./activityDataService").CategorizationRule => ({
    id,
    priority: 100,
    appPattern: "test",
    processPattern: "",
    titlePattern: "",
    categoryId: 1,
  });

  it("loads rules from the backend", async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      return [rule(1), rule(2)];
    });

    await refreshCategorizationRules();

    expect(calls).toEqual(["get_categorization_rules"]);
    const rules = get(categorizationRules);
    expect(rules).toHaveLength(2);
    expect(rules[0].id).toBe(1);
    expect(rules[1].id).toBe(2);
    expect(get(categorizationRulesError)).toBe("");
  });

  it("surfaces backend failures in the rules error store", async () => {
    mockIPC(() => {
      throw new Error("db exploded");
    });

    await refreshCategorizationRules();

    expect(get(categorizationRulesError)).toContain("db exploded");
    expect(get(categorizationRulesLoading)).toBe(false);
  });

  it("ignores a stale response when a newer reload is in flight", async () => {
    const fresh = [rule(10)];
    let resolveStale!: (rules: import("./activityDataService").CategorizationRule[]) => void;
    let calls = 0;
    mockIPC(() => {
      calls++;
      if (calls === 1) {
        return new Promise((resolve) => {
          resolveStale = resolve;
        });
      }
      return fresh;
    });

    const first = refreshCategorizationRules();
    const second = refreshCategorizationRules();

    await second;
    expect(get(categorizationRules)).toEqual(fresh);

    resolveStale([rule(99)]);
    await first;

    expect(get(categorizationRules)).toEqual(fresh);
    expect(calls).toBe(2);
  });
});

describe("category and rule write wrappers", () => {
  it("createCategory invokes the backend with the right args", async () => {
    const calls: { cmd: string; args: any }[] = [];
    const created: import("./activityDataService").Category = {
      id: 42,
      name: "Test",
      color: "#ff0000",
      productivityLevel: "neutral",
    };
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      return created;
    });

    const result = await createCategory("Test", "#ff0000", "neutral");

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("create_category");
    expect(calls[0].args).toEqual({
      name: "Test",
      color: "#ff0000",
      productivityLevel: "neutral",
    });
    expect(result).toEqual(created);
  });

  it("updateCategory invokes the backend with the right args", async () => {
    const calls: { cmd: string; args: any }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
    });

    await updateCategory(42, "Updated", "#00ff00", "productive");

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("update_category");
    expect(calls[0].args).toEqual({
      id: 42,
      name: "Updated",
      color: "#00ff00",
      productivityLevel: "productive",
    });
  });

  it("deleteCategory invokes the backend with the id", async () => {
    const calls: { cmd: string; args: any }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
    });

    await deleteCategory(42);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("delete_category");
    expect(calls[0].args).toEqual({ id: 42 });
  });

  it("createCategorizationRule invokes the backend with the rule input", async () => {
    const calls: { cmd: string; args: any }[] = [];
    const created: import("./activityDataService").CategorizationRule = {
      id: 99,
      priority: 50,
      appPattern: "Firefox",
      processPattern: "",
      titlePattern: "",
      categoryId: 1,
    };
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      return created;
    });

    const input: import("./activityDataService").CategorizationRuleInput = {
      priority: 50,
      appPattern: "Firefox",
      processPattern: "",
      titlePattern: "",
      categoryId: 1,
    };
    const result = await createCategorizationRule(input);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("create_categorization_rule");
    expect(calls[0].args).toEqual(input);
    expect(result).toEqual(created);
  });

  it("updateCategorizationRule invokes the backend with id and rule", async () => {
    const calls: { cmd: string; args: any }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
    });

    const input: import("./activityDataService").CategorizationRuleInput = {
      priority: 75,
      appPattern: "Chrome",
      processPattern: "chrome.exe",
      titlePattern: "",
      categoryId: 2,
    };
    await updateCategorizationRule(99, input);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("update_categorization_rule");
    expect(calls[0].args).toEqual({ id: 99, ...input });
  });

  it("deleteCategorizationRule invokes the backend with the id", async () => {
    const calls: { cmd: string; args: any }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
    });

    await deleteCategorizationRule(99);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("delete_categorization_rule");
    expect(calls[0].args).toEqual({ id: 99 });
  });

  it("backfillCategorization invokes the backend and returns the count", async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      return 15;
    });

    const count = await backfillCategorization();

    expect(calls).toEqual(["backfill_categorization"]);
    expect(count).toBe(15);
  });

  it("backfillCategorization surfaces backend errors", async () => {
    mockIPC(() => {
      throw new Error("constraint violation");
    });

    await expect(backfillCategorization()).rejects.toThrow("constraint violation");
  });
});
