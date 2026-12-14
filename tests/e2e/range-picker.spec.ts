import { expect, test, type Page } from "@playwright/test";
import { mockTauriIPC } from "./helpers";

/** All recorded `get_timeline_sessions` calls, in order. */
async function timelineCalls(
  page: Page
): Promise<Array<{ cmd: string; args: unknown }>> {
  return page.evaluate(() => {
    const w = window as unknown as {
      __E2E_CALLS__?: Array<{ cmd: string; args: unknown }>;
    };
    return (w.__E2E_CALLS__ ?? []).filter((c) => c.cmd === "get_timeline_sessions");
  });
}

// Expected query windows, computed in Node. The browser runs without a
// timezoneId, so it shares the machine's time zone — and these helpers
// mirror the app's calendar arithmetic (local getters + Date constructor),
// including month and year rollovers and DST transitions.

function dayWindow(now: Date): { startTime: number; endTime: number } {
  const start = new Date(now.getFullYear(), now.getMonth(), now.getDate());
  const end = new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1);
  return { startTime: start.getTime(), endTime: end.getTime() };
}

/** Monday-first week containing `now`. */
function weekWindow(now: Date): { startTime: number; endTime: number } {
  const monday = new Date(
    now.getFullYear(),
    now.getMonth(),
    now.getDate() - ((now.getDay() + 6) % 7)
  );
  const nextMonday = new Date(
    monday.getFullYear(),
    monday.getMonth(),
    monday.getDate() + 7
  );
  return { startTime: monday.getTime(), endTime: nextMonday.getTime() };
}

function monthWindow(now: Date): { startTime: number; endTime: number } {
  return {
    startTime: new Date(now.getFullYear(), now.getMonth(), 1).getTime(),
    endTime: new Date(now.getFullYear(), now.getMonth() + 1, 1).getTime(),
  };
}

function yearWindow(now: Date): { startTime: number; endTime: number } {
  return {
    startTime: new Date(now.getFullYear(), 0, 1).getTime(),
    endTime: new Date(now.getFullYear() + 1, 0, 1).getTime(),
  };
}

function isoDate(date: Date): string {
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${date.getFullYear()}-${month}-${day}`;
}

/**
 * Clicks a preset button, waits for the new `get_timeline_sessions` call
 * it triggers and asserts its query window. Presets are anchored on today,
 * so every click from any state must produce a window containing today.
 */
async function clickPresetExpectingWindow(
  page: Page,
  label: string,
  expected: { startTime: number; endTime: number }
): Promise<void> {
  const before = (await timelineCalls(page)).length;
  await page.getByRole("button", { name: label, exact: true }).click();
  await expect
    .poll(async () => (await timelineCalls(page)).length, {
      message: `waiting for the "${label}" preset to query`,
    })
    .toBeGreaterThan(before);
  const calls = await timelineCalls(page);
  expect(calls.at(-1)!.args).toEqual(expected);
}

test("preset buttons drive the timeline query window", async ({ page }) => {
  await mockTauriIPC(page, {
    get_timeline_sessions: [],
    get_grouped_data: [],
  });

  await page.goto("/timeline");
  // Let the mount query land before clicking, so call counts are stable.
  await expect
    .poll(async () => (await timelineCalls(page)).length)
    .toBeGreaterThan(0);

  // Clicking in a non-trivial order also proves the presets are
  // order-independent: each click replaces the whole range.
  await clickPresetExpectingWindow(page, "Month", monthWindow(new Date()));
  await clickPresetExpectingWindow(page, "Year", yearWindow(new Date()));
  await clickPresetExpectingWindow(page, "Day", dayWindow(new Date()));
  await clickPresetExpectingWindow(page, "Week", weekWindow(new Date()));
});

test("custom range validates its inputs and drives the query window", async ({
  page,
}) => {
  await mockTauriIPC(page, {
    get_timeline_sessions: [],
    get_grouped_data: [],
  });

  await page.goto("/timeline");
  await expect
    .poll(async () => (await timelineCalls(page)).length)
    .toBeGreaterThan(0);

  const customButton = page.getByRole("button", { name: "Custom", exact: true });
  const startInput = page.getByLabel("Custom range start");
  const endInput = page.getByLabel("Custom range end");
  const applyButton = page.getByRole("button", { name: "Apply", exact: true });

  // The panel is hidden until Custom is clicked, then pre-fills the
  // current range (today on a fresh page).
  await expect(startInput).toHaveCount(0);
  await customButton.click();
  await expect(startInput).toBeVisible();
  const todayValue = isoDate(new Date());
  await expect(startInput).toHaveValue(todayValue);
  await expect(endInput).toHaveValue(todayValue);
  await expect(applyButton).toBeEnabled();

  // An inverted range keeps Apply disabled.
  await startInput.fill("2026-01-05");
  await endInput.fill("2026-01-03");
  await expect(applyButton).toBeDisabled();

  // Fixing the end date enables Apply; applying queries start day up to
  // (but not including) the day after the end day.
  await endInput.fill("2026-01-08");
  await expect(applyButton).toBeEnabled();

  const before = (await timelineCalls(page)).length;
  await applyButton.click();
  await expect
    .poll(async () => (await timelineCalls(page)).length, {
      message: "waiting for the custom range to query",
    })
    .toBeGreaterThan(before);
  const calls = await timelineCalls(page);
  expect(calls.at(-1)!.args).toEqual({
    startTime: new Date(2026, 0, 5).getTime(),
    endTime: new Date(2026, 0, 9).getTime(),
  });

  // A preset click closes the custom panel again.
  await page.getByRole("button", { name: "Week", exact: true }).click();
  await expect(startInput).toHaveCount(0);
});