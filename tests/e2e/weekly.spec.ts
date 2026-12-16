import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { mockTauriIPC, updateScenario } from "./helpers";

const HOUR = 3_600_000;

/**
 * The Monday-first week containing `anchor`, midnight-aligned — computed in
 * Node with the same local Date logic as the app's `weekWindowMs`: Playwright
 * runs without a `timezoneId`, so the browser uses the machine's timezone
 * (the same one Node uses) and both compute identical midnights.
 */
function weekWindow(anchor: Date): { dayStarts: number[]; endMs: number } {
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
    endMs: new Date(year, month, day - mondayOffset + 7).getTime(),
  };
}

function shiftDays(base: Date, days: number): Date {
  return new Date(base.getFullYear(), base.getMonth(), base.getDate() + days);
}

type IpcCall = { cmd: string; args: unknown };

async function ipcCalls(page: Page): Promise<IpcCall[]> {
  return page.evaluate(() => {
    const w = window as unknown as { __E2E_CALLS__?: IpcCall[] };
    return w.__E2E_CALLS__ ?? [];
  });
}

function weekCalls(calls: IpcCall[]): IpcCall[] {
  return calls.filter((c) => c.cmd === "get_weekly_report");
}

type WeeklyFixture = {
  days: Array<{ dayStartMs: number; totalMs: number }>;
  totalMs: number;
  activeMs: number;
  idleMs: number;
  prevTotalMs: number;
  topApps: Array<{ name: string; totalMs: number }>;
  topCategories: Array<{ name: string; totalMs: number }>;
};

/**
 * Monday 4h + Tuesday 2h, nothing else: 6h total of which 5h active and 1h
 * idle, against an 8h previous week (a 2h drop). The top lists exercise the
 * link rule — every category links except the virtual "Uncategorized".
 */
function reportFixture(): WeeklyFixture {
  const { dayStarts } = weekWindow(new Date());
  return {
    days: dayStarts.map((dayStartMs, i) => ({
      dayStartMs,
      totalMs: i === 0 ? 4 * HOUR : i === 1 ? 2 * HOUR : 0,
    })),
    totalMs: 6 * HOUR,
    activeMs: 5 * HOUR,
    idleMs: 1 * HOUR,
    prevTotalMs: 8 * HOUR,
    topApps: [
      { name: "Code", totalMs: 4 * HOUR },
      { name: "Firefox", totalMs: 2 * HOUR },
    ],
    topCategories: [
      { name: "Focus", totalMs: 5 * HOUR },
      { name: "Uncategorized", totalMs: 1 * HOUR },
    ],
  };
}

test("the weekly page renders totals, day bars, top lists and the label", async ({
  page,
}) => {
  const fixture = reportFixture();
  await mockTauriIPC(page, { get_weekly_report: fixture });

  await page.goto("/weekly");

  // The sidebar leads to the page.
  await expect(
    page.getByRole("link", { name: "Weekly" }).first()
  ).toHaveAttribute("href", "/weekly");

  // The window label is rendered (never during prerender, set on mount).
  await expect(page.locator("[data-week-label]")).toBeVisible();

  // Tiles: minute-precision totals with the delta against the previous week.
  await expect(
    page.locator(`[data-week-total="${fixture.totalMs}"]`)
  ).toHaveText("6h");
  await expect(
    page.locator(`[data-week-active="${fixture.activeMs}"]`)
  ).toHaveText("5h");
  await expect(
    page.locator(`[data-week-idle="${fixture.idleMs}"]`)
  ).toHaveText("1h");
  await expect(page.getByText("-2h vs previous week")).toBeVisible();

  // Seven day bars, Monday first.
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  // Hovering a day bar shows its total...
  await page
    .locator(`button[data-day="${fixture.days[0].dayStartMs}"]`)
    .hover();
  await expect(page.getByRole("tooltip")).toHaveText("Mon — 4h");

  // ...including the empty-day message.
  await page.mouse.move(0, 0);
  await page
    .locator(`button[data-day="${fixture.days[2].dayStartMs}"]`)
    .hover();
  await expect(page.getByRole("tooltip")).toHaveText("Wed — no time");

  // Top apps: link rows, largest first.
  const appLinks = page.locator("[data-top-app-link]");
  await expect(appLinks).toHaveCount(2);
  await expect(appLinks.nth(0)).toHaveAttribute("data-top-app-link", "Code");
  await expect(appLinks.nth(0)).toHaveAttribute("href", "/apps/Code");
  await expect(appLinks.nth(1)).toHaveAttribute("data-top-app-link", "Firefox");
  await expect(
    page
      .locator("li")
      .filter({ has: page.locator('[data-top-app-link="Code"]') })
  ).toContainText("4h");

  // Top categories: "Focus" links, the virtual "Uncategorized" bucket does
  // not (it has no category id, so no detail page — plain text).
  const categoryLinks = page.locator("[data-top-category-link]");
  await expect(categoryLinks).toHaveCount(1);
  await expect(categoryLinks.nth(0)).toHaveAttribute(
    "data-top-category-link",
    "Focus"
  );
  await expect(
    page
      .locator("li")
      .filter({ has: page.locator('[data-top-category-link="Focus"]') })
  ).toContainText("5h");
  await expect(page.getByText("Uncategorized")).toBeVisible();
});

test("requests the exact Monday-first week window, computed client-side", async ({
  page,
}) => {
  await mockTauriIPC(page, { get_weekly_report: reportFixture() });

  await page.goto("/weekly");
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  // The backend receives client-computed local midnights and no timezone:
  // it never derives calendar boundaries itself.
  const calls = weekCalls(await ipcCalls(page));
  expect(calls).toHaveLength(1);
  expect(calls[0]).toEqual({
    cmd: "get_weekly_report",
    args: weekWindow(new Date()),
  });
});

test("navigating weeks re-queries the shifted window and updates the label", async ({
  page,
}) => {
  await mockTauriIPC(page, { get_weekly_report: reportFixture() });

  await page.goto("/weekly");
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  const labelBefore = (
    await page.locator("[data-week-label]").textContent()
  )?.trim();

  // Previous week: a second query with the shifted window ...
  await page.getByRole("button", { name: "Previous week" }).click();
  await expect
    .poll(async () => weekCalls(await ipcCalls(page)).length)
    .toBe(2);
  expect(weekCalls(await ipcCalls(page)).at(-1)).toEqual({
    cmd: "get_weekly_report",
    args: weekWindow(shiftDays(new Date(), -7)),
  });

  // ... and a different label.
  const labelAfter = (
    await page.locator("[data-week-label]").textContent()
  )?.trim();
  expect(labelAfter).not.toEqual(labelBefore);

  // Next week: back to the current week, label restored.
  await page.getByRole("button", { name: "Next week" }).click();
  await expect
    .poll(async () => weekCalls(await ipcCalls(page)).length)
    .toBe(3);
  expect(weekCalls(await ipcCalls(page)).at(-1)).toEqual({
    cmd: "get_weekly_report",
    args: weekWindow(new Date()),
  });
  expect(
    (await page.locator("[data-week-label]").textContent())?.trim()
  ).toEqual(labelBefore);
});

test("shows the empty state when nothing was recorded", async ({ page }) => {
  const { dayStarts } = weekWindow(new Date());
  await mockTauriIPC(page, {
    get_weekly_report: {
      days: dayStarts.map((dayStartMs) => ({ dayStartMs, totalMs: 0 })),
      totalMs: 0,
      activeMs: 0,
      idleMs: 0,
      prevTotalMs: 0,
      topApps: [],
      topCategories: [],
    },
  });

  await page.goto("/weekly");

  await expect(
    page.getByText("No activity recorded this week.")
  ).toBeVisible();
  await expect(page.locator("button[data-day]")).toHaveCount(0);
});

test("surfaces backend failures on the weekly page", async ({ page }) => {
  await mockTauriIPC(page, {
    get_weekly_report: { __throws: "weekly exploded" },
  });

  await page.goto("/weekly");

  // The store holds the command's raw rejection string (Tauri rejects with
  // the `Err(String)` payload as-is) and the branch renders it bare.
  await expect(page.getByText("weekly exploded")).toBeVisible();
  await expect(
    page.getByText("No activity recorded this week.")
  ).toHaveCount(0);
});

test("exporting CSV goes through the save dialog and reports the day count", async ({
  page,
}) => {
  const { dayStarts, endMs } = weekWindow(new Date());
  await mockTauriIPC(page, { get_weekly_report: reportFixture() });

  await page.goto("/weekly");
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  await updateScenario(page, {
    "plugin:dialog|save": "C:\\exports\\weekly-report.csv",
    export_weekly_report_csv: 7,
  });

  await page.getByRole("button", { name: "Export CSV" }).click();

  // The dialog was asked for a dated .csv file ...
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "plugin:dialog|save"))
    .toBe(true);
  const saveCall = (await ipcCalls(page)).find(
    (c) => c.cmd === "plugin:dialog|save"
  );
  const options = (saveCall?.args as { options: Record<string, unknown> })?.options;
  expect(options?.defaultPath).toMatch(/^weekly-report-\d{4}-\d{2}-\d{2}\.csv$/);
  expect(options?.filters).toEqual([{ name: "CSV", extensions: ["csv"] }]);

  // ... and the export command ran with the picked path and the viewed
  // week's window, once.
  await expect
    .poll(async () =>
      (await ipcCalls(page)).filter((c) => c.cmd === "export_weekly_report_csv")
        .length
    )
    .toBe(1);
  const exportCall = (await ipcCalls(page)).find(
    (c) => c.cmd === "export_weekly_report_csv"
  );
  expect(exportCall?.args).toEqual({
    path: "C:\\exports\\weekly-report.csv",
    dayStarts,
    endMs,
  });
  await expect(
    page.getByText("Exported 7 days to C:\\exports\\weekly-report.csv.")
  ).toBeVisible();
});

test("exporting JSON calls the JSON command; a one-day count keeps its grammar", async ({
  page,
}) => {
  const { dayStarts, endMs } = weekWindow(new Date());
  await mockTauriIPC(page, { get_weekly_report: reportFixture() });

  await page.goto("/weekly");
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  await updateScenario(page, {
    "plugin:dialog|save": "C:\\exports\\weekly-report.json",
    export_weekly_report_json: 1,
  });

  await page.getByRole("button", { name: "Export JSON" }).click();

  await expect
    .poll(async () =>
      (await ipcCalls(page)).filter((c) => c.cmd === "export_weekly_report_json")
        .length
    )
    .toBe(1);
  const exportCall = (await ipcCalls(page)).find(
    (c) => c.cmd === "export_weekly_report_json"
  );
  // The JSON export is window-parameterized like the CSV one.
  expect(exportCall?.args).toEqual({
    path: "C:\\exports\\weekly-report.json",
    dayStarts,
    endMs,
  });
  expect(
    (await ipcCalls(page)).filter((c) => c.cmd === "export_weekly_report_csv")
  ).toHaveLength(0);
  await expect(
    page.getByText("Exported 1 day to C:\\exports\\weekly-report.json.")
  ).toBeVisible();
});

test("cancelling the save dialog performs no export", async ({ page }) => {
  await mockTauriIPC(page, { get_weekly_report: reportFixture() });

  await page.goto("/weekly");
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  await updateScenario(page, { "plugin:dialog|save": null });

  await page.getByRole("button", { name: "Export CSV" }).click();

  // The dialog really opened (and was cancelled by the null answer) ...
  await expect
    .poll(async () => (await ipcCalls(page)).some((c) => c.cmd === "plugin:dialog|save"))
    .toBe(true);

  // ... so nothing was exported and no status is shown.
  expect(
    (await ipcCalls(page)).filter((c) =>
      c.cmd.startsWith("export_weekly_report")
    )
  ).toHaveLength(0);
  await expect(page.getByText(/^Exported/)).toHaveCount(0);
});