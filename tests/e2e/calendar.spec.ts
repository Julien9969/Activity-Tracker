import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { EMPTY_DASHBOARD, mockTauriIPC } from "./helpers";

/**
 * The local day midnights of the month containing "now", plus the exclusive
 * end of the last one — the exact window the calendar card sends. Computed
 * in Node with the same local Date logic as the app: Playwright runs without
 * a `timezoneId`, so the browser uses the machine's timezone — the same one
 * Node uses — and both compute identical midnights.
 */
function currentMonthWindow(): { dayStarts: number[]; endMs: number } {
  const now = new Date();
  const year = now.getFullYear();
  const month = now.getMonth();
  const daysInMonth = new Date(year, month + 1, 0).getDate();
  const dayStarts: number[] = [];
  for (let day = 1; day <= daysInMonth; day++) {
    dayStarts.push(new Date(year, month, day).getTime());
  }
  return { dayStarts, endMs: new Date(year, month + 1, 1).getTime() };
}

function dayButton(page: Page, dayStartMs: number) {
  return page.locator(`button[data-day-start-ms="${dayStartMs}"]`);
}

async function findCall(
  page: Page,
  cmd: string
): Promise<{ cmd: string; args: unknown } | null> {
  return page.evaluate((cmd: string) => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).find((c) => c.cmd === cmd) ?? null;
  }, cmd);
}

const TWO_AND_A_HALF_HOURS = 150 * 60_000;

test("the calendar card shows the real month grid with per-day totals on hover", async ({
  page,
}) => {
  const { dayStarts } = currentMonthWindow();
  await mockTauriIPC(page, {
    get_daily_totals: [
      { dayStartMs: dayStarts[14], totalMs: TWO_AND_A_HALF_HOURS },
      { dayStartMs: dayStarts[15], totalMs: 45 * 60_000 },
    ],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // The fake entries are gone for good.
  await expect(page.getByText("TODO snooze")).toHaveCount(0);
  await expect(page.getByText("Upcoming (fake) entries")).toHaveCount(0);

  // A Monday-first grid with one button per day of the current month.
  await expect(page.getByText("Mon", { exact: true })).toBeVisible();
  await expect(page.locator("button[data-day-start-ms]")).toHaveCount(dayStarts.length);

  // Days with time carry a dot indicator; days without do not.
  await expect(dayButton(page, dayStarts[14]).locator('span[aria-hidden="true"]')).toHaveCount(1);
  await expect(dayButton(page, dayStarts[0]).locator('span[aria-hidden="true"]')).toHaveCount(0);

  // Hovering shows the day's total...
  const day15 = dayButton(page, dayStarts[14]);
  await day15.hover();
  await expect(page.getByRole("tooltip")).toHaveText("2h 30m recorded");

  // ...including the zero-time message on a day without activity.
  await dayButton(page, dayStarts[0]).hover();
  await expect(page.getByRole("tooltip")).toHaveText("No time recorded");

  // Keyboard focus works the same as hover.
  await page.mouse.move(0, 0);
  await day15.focus();
  await expect(page.getByRole("tooltip")).toHaveText("2h 30m recorded");
});

test("requests exactly the current month's day windows", async ({ page }) => {
  const { dayStarts, endMs } = currentMonthWindow();
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");
  await expect(page.getByText("No activity recorded this month.")).toBeVisible();

  // The backend receives the client-computed midnights, never a month it
  // would have to derive itself.
  expect(await findCall(page, "get_daily_totals")).toEqual({
    cmd: "get_daily_totals",
    args: { dayStarts, endMs },
  });
  // With no time this month, no day buttons are rendered.
  await expect(page.locator("button[data-day-start-ms]")).toHaveCount(0);
});

test("surfaces backend failures in the calendar card", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: { __throws: "calendar exploded" },
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // refreshCalendar stores String(err), which is "Error: calendar exploded".
  await expect(page.getByText("calendar exploded")).toBeVisible();
  await expect(page.getByText("No activity recorded this month.")).toHaveCount(0);
});