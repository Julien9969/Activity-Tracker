import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { EMPTY_DASHBOARD, mockTauriIPC } from "./helpers";

/**
 * Roadmap item 41: the month calendar was removed from the main page —
 * the sidebar's range calendar is the only calendar left. The old spec
 * tested the removed month grid (per-day totals on hover, the exact
 * month window, backend errors); it went away together with the
 * feature. These tests pin both halves of the change instead: the main
 * page renders no calendar and issues no calendar query, and the
 * sidebar still renders its range calendar.
 */

/** All recorded IPC calls, in order. */
async function calls(page: Page): Promise<string[]> {
  return page.evaluate(() => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).map((c) => c.cmd);
  });
}

test("the main page renders no calendar", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // Positive control: the page itself rendered — the donut card's title
  // is always present, so a crash could not make the negative
  // assertions below pass vacuously.
  await expect(page.getByText("App Usage")).toBeVisible();

  // The month grid — day buttons, its empty-state message — is gone for
  // good. (The sidebar's range calendar renders different elements and
  // never carries data-day-start-ms.)
  await expect(page.locator("button[data-day-start-ms]")).toHaveCount(0);
  await expect(page.getByText("No activity recorded this month.")).toHaveCount(0);

  // The calendar's data query is never issued from the main page either.
  expect(await calls(page)).not.toContain("get_daily_totals");
});

test("the sidebar keeps its range calendar", async ({ page }) => {
  await mockTauriIPC(page, {
    get_daily_totals: [],
    get_grouped_data: [],
    get_dashboard_summary: EMPTY_DASHBOARD,
  });

  await page.goto("/");

  // The sidebar is expanded by default, so the range calendar renders:
  // its day cells are role="gridcell" and carry data-value (an ISO
  // date) — attributes of the bits-ui calendar shared by the range
  // calendar.
  const sidebar = page.locator('[data-slot="sidebar"][data-state="expanded"]');
  await expect(sidebar).toBeVisible();
  const dayCells = sidebar.locator('[role="gridcell"]');
  expect(await dayCells.count()).toBeGreaterThanOrEqual(28);
  await expect(dayCells.first()).toHaveAttribute("data-value", /\d{4}-\d{2}-\d{2}/);
});