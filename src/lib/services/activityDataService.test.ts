import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { CalendarDate } from "@internationalized/date";
import { get } from "svelte/store";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  chartData,
  error,
  isLoading,
  refreshData,
  selectedRange,
  totalMinutes,
} from "./activityDataService";

type GroupedDataArgs = { groupBy: string; startTime: number; endTime: number };

function selectDay(year: number, month: number, day: number) {
  const day1 = new CalendarDate(year, month, day);
  selectedRange.set({ start: day1, end: day1 });
}

beforeEach(() => {
  chartData.set([]);
  totalMinutes.set(0);
  error.set("");
  isLoading.set(true);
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
    const end = new Date(args.endTime);
    expect(end.getDate()).toBe(15);
    expect([end.getHours(), end.getMinutes(), end.getSeconds()]).toEqual([23, 59, 59]);
    expect(args.endTime).toBeGreaterThan(args.startTime);

    expect(get(chartData)).toEqual([
      { app: "Code", duration: 10, color: "var(--chart-1)" },
      { app: "Firefox", duration: 3, color: "var(--chart-2)" },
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