import { expect, test } from "@playwright/test";
import type { Page } from "@playwright/test";
import { mockTauriIPC } from "./helpers";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

/**
 * The trailing-30-calendar-days window ending today, midnight-aligned —
 * computed in Node with the same local Date logic as the app: Playwright
 * runs without a `timezoneId`, so the browser uses the machine's timezone
 * (the same one Node uses) and both compute identical midnights.
 */
function trendsWindow(): { startTime: number; endTime: number } {
  const now = new Date();
  const year = now.getFullYear();
  const month = now.getMonth();
  const day = now.getDate();
  return {
    startTime: new Date(year, month, day - 29).getTime(),
    endTime: new Date(year, month, day + 1).getTime(),
  };
}

/** Local wall-clock time on the test day, so fixtures are TZ-stable. */
function at(hour: number, minute = 0): number {
  const d = new Date();
  d.setHours(hour, minute, 0, 0);
  return d.getTime();
}

type TrendSession = {
  appName: string;
  title: string;
  startMs: number;
  durationMs: number;
};

function session(
  appName: string,
  title: string,
  startMs: number,
  durationMs: number
): TrendSession {
  return { appName, title, startMs, durationMs };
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

// Four tracked sessions starting 09:00, 11:30, 12:00 and 13:00: two app
// switches (Code→Firefox, Firefox→Code; Code→Code is *not* one), four
// tracked sessions, and a clean top-five ordering 2h / 1h / 45m / 30m.
const FIXTURE: TrendSession[] = [
  session("Code", "main.rs", at(9), 2 * HOUR),
  session("Firefox", "docs", at(11, 30), 30 * MINUTE),
  session("Code", "tests", at(12), 45 * MINUTE),
  session("Code", "cargo", at(13), 1 * HOUR),
];

test("the trends page renders hour, weekday, switching and focus-block trends", async ({
  page,
}) => {
  await mockTauriIPC(page, { get_trends_sessions: FIXTURE });

  await page.goto("/trends");

  // The sidebar leads to the page.
  await expect(
    page.getByRole("link", { name: "Trends" }).first()
  ).toHaveAttribute("href", "/trends");

  // 24 hour bars and 7 weekday bars, one per bucket.
  await expect(page.locator("button[data-hour]")).toHaveCount(24);
  await expect(page.locator("button[data-day]")).toHaveCount(7);

  // Switching tiles: the switch count and the tracked total.
  await expect(page.locator("[data-app-switches]")).toHaveText("2");
  await expect(page.getByText("across 4 tracked sessions")).toBeVisible();
  await expect(page.getByText("4h 15m", { exact: true })).toBeVisible();

  // Focus blocks: longest first — 2h Code, 1h Code, 45m Code, 30m Firefox.
  const blocks = page.locator("[data-focus-app]");
  await expect(blocks).toHaveCount(4);
  await expect(blocks.nth(0)).toHaveAttribute("data-focus-app", "Code");
  await expect(blocks.nth(0)).toContainText("2h");
  await expect(blocks.nth(3)).toHaveAttribute("data-focus-app", "Firefox");

  // Hovering an hour bar shows its total...
  await page.locator('button[data-hour="9"]').hover();
  await expect(page.getByRole("tooltip")).toHaveText("09:00 — 2h");

  // ...including the empty-hour message.
  await page.locator('button[data-hour="3"]').hover();
  await expect(page.getByRole("tooltip")).toHaveText("03:00 — no time");

  // And the weekday bars: every fixture session starts today, so today's
  // bar carries the full tracked total and every other weekday is empty.
  // Both assertions are computed from the run day so the test never
  // depends on a fixed weekday.
  const WEEKDAY_NAMES = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
  const todayName = WEEKDAY_NAMES[new Date().getDay()];
  const otherName = WEEKDAY_NAMES[(new Date().getDay() + 1) % 7];

  await page.mouse.move(0, 0);
  await page.locator(`button[data-day="${todayName}"]`).hover();
  await expect(page.getByRole("tooltip")).toHaveText(`${todayName} — 4h 15m`);

  await page.mouse.move(0, 0);
  await page.locator(`button[data-day="${otherName}"]`).hover();
  await expect(page.getByRole("tooltip")).toHaveText(`${otherName} — no time`);
});

test("requests the exact trailing-30-day window, computed client-side", async ({
  page,
}) => {
  await mockTauriIPC(page, { get_trends_sessions: FIXTURE });

  await page.goto("/trends");
  await expect(page.locator("button[data-hour]")).toHaveCount(24);

  // The backend receives client-computed local midnights and no timezone:
  // it never derives calendar boundaries itself.
  expect(await findCall(page, "get_trends_sessions")).toEqual({
    cmd: "get_trends_sessions",
    args: trendsWindow(),
  });
});

test("shows the empty state when nothing was recorded", async ({ page }) => {
  await mockTauriIPC(page, { get_trends_sessions: [] });

  await page.goto("/trends");

  await expect(
    page.getByText("No activity recorded in the last 30 days.")
  ).toBeVisible();
  await expect(page.locator("button[data-hour]")).toHaveCount(0);
});

test("surfaces backend failures on the trends page", async ({ page }) => {
  await mockTauriIPC(page, {
    get_trends_sessions: { __throws: "trends exploded" },
  });

  await page.goto("/trends");

  // The store holds the command's raw rejection string (Tauri rejects with
  // the `Err(String)` payload as-is) and the branch renders it bare.
  await expect(page.getByText("trends exploded")).toBeVisible();
  await expect(
    page.getByText("No activity recorded in the last 30 days.")
  ).toHaveCount(0);
});